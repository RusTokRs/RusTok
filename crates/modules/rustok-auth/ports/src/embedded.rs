//! Embedded owner projection and reference fences. A consumer does not open
//! a new transaction or query the Auth application's private columns.
use std::collections::BTreeMap;

use rustok_api::{
    locale::{
        PLATFORM_FALLBACK_LOCALE, UNKNOWN_PROVENANCE_LOCALE, resolve_by_locale_with_fallback,
    },
    normalize_locale_tag,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement, Value};
use uuid::Uuid;

use crate::OAuthApplicationOption;

/// Admit an existing active, unrevoked application in the exact namespace.
/// The lock remains in the supplied transaction; PostgreSQL contention is
/// returned immediately and SQLite callers already reserve their writer.
pub async fn lock_active_oauth_application(
    txn: &DatabaseTransaction,
    namespace_id: Uuid,
    app_id: Uuid,
) -> Result<bool, DbErr> {
    if namespace_id.is_nil() || app_id.is_nil() {
        return Ok(false);
    }
    let backend = txn.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            "SELECT id FROM oauth_apps WHERE id = $1 AND tenant_id = $2 AND is_active = TRUE AND revoked_at IS NULL FOR SHARE NOWAIT"
        }
        DbBackend::Sqlite => {
            "SELECT id FROM oauth_apps WHERE id = ?1 AND tenant_id = ?2 AND is_active = TRUE AND revoked_at IS NULL"
        }
        _ => {
            return Err(DbErr::Custom(
                "OAuth reference admission backend unsupported".into(),
            ));
        }
    };
    Ok(txn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [app_id.into(), namespace_id.into()],
        ))
        .await?
        .is_some())
}

/// Resolve only the internal application ID for trusted, already admitted
/// Auth client evidence. No OAuth credentials or presentation data are read.
pub async fn read_active_oauth_application_id_by_client(
    db: &impl ConnectionTrait,
    namespace_id: Uuid,
    client_id: Uuid,
) -> Result<Option<Uuid>, DbErr> {
    if namespace_id.is_nil() || client_id.is_nil() {
        return Ok(None);
    }
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            "SELECT id FROM oauth_apps WHERE tenant_id = $1 AND client_id = $2 AND is_active = TRUE AND revoked_at IS NULL LIMIT 2"
        }
        DbBackend::Sqlite => {
            "SELECT id FROM oauth_apps WHERE tenant_id = ?1 AND client_id = ?2 AND is_active = TRUE AND revoked_at IS NULL LIMIT 2"
        }
        DbBackend::MySql => {
            "SELECT id FROM oauth_apps WHERE tenant_id = ? AND client_id = ? AND is_active = TRUE AND revoked_at IS NULL LIMIT 2"
        }
        _ => {
            return Err(DbErr::Custom(
                "OAuth identity lookup backend unsupported".into(),
            ));
        }
    };
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [namespace_id.into(), client_id.into()],
        ))
        .await?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => {
            let id = row.try_get::<Uuid>("", "id")?;
            if id.is_nil() {
                return Err(DbErr::Custom(
                    "OAuth identity lookup returned a nil ID".into(),
                ));
            }
            Ok(Some(id))
        }
        _ => Err(DbErr::Custom(
            "OAuth identity lookup returned ambiguous IDs".into(),
        )),
    }
}

/// Pin existing application identities before a consumer's cascading child
/// deletion. Inactive/revoked applications remain removable. Deduplicate and
/// lock UUIDs in global order, using bounded SQL batches. A missing identity
/// returns false: the transaction owner must abort and retry the command.
pub async fn pin_oauth_application_references(
    txn: &DatabaseTransaction,
    namespace_id: Uuid,
    app_ids: &[Uuid],
) -> Result<bool, DbErr> {
    if namespace_id.is_nil() || app_ids.iter().any(Uuid::is_nil) {
        return Ok(false);
    }
    if txn.get_database_backend() != DbBackend::Postgres {
        return Err(DbErr::Custom("OAuth parent pin requires PostgreSQL".into()));
    }
    let mut ids = app_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    for chunk in ids.chunks(128) {
        let binds = (2..=chunk.len() + 1)
            .map(|i| format!("${i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT id FROM oauth_apps WHERE tenant_id = $1 AND id IN ({binds}) ORDER BY id FOR KEY SHARE NOWAIT"
        );
        let mut values: Vec<Value> = vec![namespace_id.into()];
        values.extend(chunk.iter().copied().map(Value::from));
        let rows = txn
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                sql,
                values,
            ))
            .await?;
        let observed = rows
            .iter()
            .map(|row| row.try_get::<Uuid>("", "id"))
            .collect::<Result<Vec<_>, _>>()?;
        if observed.as_slice() != chunk {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Trusted admin directory: one snapshot for current active app membership
/// and localized names. No credentials, scopes, secrets, or descriptions are
/// projected. The caller must already have admitted the namespace and read.
pub async fn read_active_oauth_application_options(
    db: &impl ConnectionTrait,
    namespace_id: Uuid,
    requested_locale: Option<&str>,
    fallback_locale: Option<&str>,
) -> Result<Vec<OAuthApplicationOption>, DbErr> {
    if namespace_id.is_nil() {
        return Ok(Vec::new());
    }
    let backend = db.get_database_backend();
    let bind = match backend {
        DbBackend::Postgres => "$1",
        DbBackend::Sqlite => "?1",
        DbBackend::MySql => "?",
        _ => return Err(DbErr::Custom("OAuth directory backend unsupported".into())),
    };
    let sql = format!(
        "SELECT oa.id AS app_id, oa.slug, oa.app_type, tr.locale, tr.name FROM oauth_apps oa \
         LEFT JOIN oauth_app_translations tr ON tr.app_id = oa.id AND tr.tenant_id = oa.tenant_id \
         WHERE oa.tenant_id = {bind} AND oa.is_active = TRUE AND oa.revoked_at IS NULL \
         ORDER BY oa.slug, oa.id, tr.locale"
    );
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [namespace_id.into()],
        ))
        .await?;
    let mut apps: BTreeMap<Uuid, (OAuthApplicationOption, Vec<(String, String)>)> = BTreeMap::new();
    for row in rows {
        let id = row.try_get::<Uuid>("", "app_id")?;
        let slug = row.try_get::<String>("", "slug")?;
        let app_type = row.try_get::<String>("", "app_type")?;
        let entry = apps.entry(id).or_insert_with(|| {
            (
                OAuthApplicationOption {
                    id,
                    slug: slug.clone(),
                    name: slug,
                    app_type,
                    is_active: true,
                },
                Vec::new(),
            )
        });
        match (
            row.try_get::<Option<String>>("", "locale")?,
            row.try_get::<Option<String>>("", "name")?,
        ) {
            (Some(locale), Some(name)) => entry.1.push((locale, name)),
            (None, None) => {}
            _ => {
                return Err(DbErr::Custom(
                    "OAuth directory translation is incomplete".into(),
                ));
            }
        }
    }
    let mut options = apps
        .into_values()
        .map(|(mut app, translations)| {
            app.name = select_oauth_application_display_name(
                &translations,
                requested_locale,
                fallback_locale,
                &app.slug,
            );
            app
        })
        .collect::<Vec<_>>();
    options.sort_by(|left, right| (&left.slug, left.id).cmp(&(&right.slug, right.id)));
    Ok(options)
}

/// Auth-owned locale fallback; unknown provenance never becomes runtime copy.
pub fn select_oauth_application_display_name(
    translations: &[(String, String)],
    requested_locale: Option<&str>,
    fallback_locale: Option<&str>,
    slug: &str,
) -> String {
    let requested = requested_locale
        .and_then(normalize_locale_tag)
        .filter(|v| v != UNKNOWN_PROVENANCE_LOCALE);
    let fallback = fallback_locale
        .and_then(normalize_locale_tag)
        .filter(|v| v != UNKNOWN_PROVENANCE_LOCALE);
    let authored = translations
        .iter()
        .filter(|(locale, _)| {
            normalize_locale_tag(locale).as_deref() != Some(UNKNOWN_PROVENANCE_LOCALE)
        })
        .cloned()
        .collect::<Vec<_>>();
    let primary = requested
        .as_deref()
        .or(fallback.as_deref())
        .unwrap_or(PLATFORM_FALLBACK_LOCALE);
    resolve_by_locale_with_fallback(&authored, primary, fallback.as_deref(), |(locale, _)| {
        locale.as_str()
    })
    .item
    .map(|(_, name)| name.clone())
    .unwrap_or_else(|| slug.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn directory_and_admission_use_exact_active_namespace() {
        use sea_orm::{Database, TransactionTrait};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE oauth_apps (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, slug TEXT NOT NULL, app_type TEXT NOT NULL, is_active BOOLEAN NOT NULL, revoked_at TEXT NULL, client_id TEXT NOT NULL)",
        ).await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE oauth_app_translations (tenant_id TEXT NOT NULL, app_id TEXT NOT NULL, locale TEXT NOT NULL, name TEXT NOT NULL)",
        ).await.unwrap();
        let ns = Uuid::new_v4();
        let foreign_ns = Uuid::new_v4();
        let active = Uuid::new_v4();
        let unlocalized = Uuid::new_v4();
        let revoked = Uuid::new_v4();
        let inactive = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        for (id, owner, slug, enabled, revoked_at) in [
            (active, ns, "a", true, None),
            (unlocalized, ns, "b", true, None),
            (revoked, ns, "c", true, Some("2026-01-01")),
            (inactive, ns, "d", false, None),
            (foreign, foreign_ns, "e", true, None),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO oauth_apps VALUES (?1, ?2, ?3, 'machine', ?4, ?5, ?1)",
                [
                    id.into(),
                    owner.into(),
                    slug.into(),
                    enabled.into(),
                    revoked_at.map(str::to_owned).into(),
                ],
            ))
            .await
            .unwrap();
        }
        for (owner, app, locale, name) in [
            (ns, active, "en", "English"),
            (ns, active, "ru", "Russian"),
            (foreign_ns, active, "fr", "Foreign"),
            (ns, unlocalized, "und", "Legacy"),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO oauth_app_translations VALUES (?1, ?2, ?3, ?4)",
                [owner.into(), app.into(), locale.into(), name.into()],
            ))
            .await
            .unwrap();
        }
        let options = read_active_oauth_application_options(&db, ns, Some("fr"), Some("ru"))
            .await
            .unwrap();
        assert_eq!(
            options
                .iter()
                .map(|app| (app.id, app.name.as_str()))
                .collect::<Vec<_>>(),
            vec![(active, "Russian"), (unlocalized, "b")]
        );
        assert!(
            read_active_oauth_application_options(&db, Uuid::nil(), None, None)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            read_active_oauth_application_id_by_client(&db, ns, active)
                .await
                .unwrap(),
            Some(active)
        );
        for id in [revoked, inactive, foreign, Uuid::nil(), Uuid::new_v4()] {
            assert_eq!(
                read_active_oauth_application_id_by_client(&db, ns, id)
                    .await
                    .unwrap(),
                None
            );
        }
        assert_eq!(
            read_active_oauth_application_id_by_client(&db, foreign_ns, active)
                .await
                .unwrap(),
            None
        );
        let txn = db.begin().await.unwrap();
        assert!(
            lock_active_oauth_application(&txn, ns, active)
                .await
                .unwrap()
        );
        for id in [revoked, inactive, foreign, Uuid::nil(), Uuid::new_v4()] {
            assert!(!lock_active_oauth_application(&txn, ns, id).await.unwrap());
        }
        assert!(
            !lock_active_oauth_application(&txn, foreign_ns, active)
                .await
                .unwrap()
        );
        txn.rollback().await.unwrap();
        // A damaged or incomplete schema must not choose an arbitrary match.
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE oauth_apps SET client_id = ?1 WHERE id = ?2",
            [active.into(), unlocalized.into()],
        ))
        .await
        .unwrap();
        assert!(
            read_active_oauth_application_id_by_client(&db, ns, active)
                .await
                .is_err()
        );
    }

    #[test]
    fn select_oauth_application_display_name_prefers_requested_default_and_slug_without_und() {
        let translations = vec![
            ("en".to_string(), "Storefront App".to_string()),
            ("ru".to_string(), "Витрина".to_string()),
            ("und".to_string(), "Legacy".to_string()),
        ];

        assert_eq!(
            select_oauth_application_display_name(
                &translations,
                Some("ru"),
                Some("en"),
                "storefront"
            ),
            "Витрина"
        );
        assert_eq!(
            select_oauth_application_display_name(
                &translations,
                Some("de"),
                Some("en"),
                "storefront"
            ),
            "Storefront App"
        );
        assert_eq!(
            select_oauth_application_display_name(
                &[("und".to_string(), "Legacy".to_string())],
                None,
                None,
                "storefront"
            ),
            "storefront"
        );
        assert_eq!(
            select_oauth_application_display_name(&[], Some("en"), Some("en"), "storefront"),
            "storefront"
        );
    }
}
