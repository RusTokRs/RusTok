//! One-time transfer of the previously effective language policy to each
//! Channel. Run with old writers drained; no serving reader consults this
//! historical Tenant representation.
use rustok_api::RuntimeLocale;
use rustok_channel_ports::{
    CHANNEL_LOCALE_POLICY_KEY, ChannelLocaleConfiguration, ChannelLocalePolicy,
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ConnectionTrait, EntityTrait, PaginatorTrait, QueryOrder,
    Statement, TransactionTrait,
};
use sea_orm_migration::prelude::*;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

use crate::entities::channel;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviousConfiguration {
    revision: i64,
    policy: Option<PreviousPolicy>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviousPolicy {
    locales: Vec<String>,
    default_locale: String,
}

fn invalid() -> DbErr {
    DbErr::Custom("Invalid or empty historical Channel language policy; resolve configuration before migration".into())
}

fn locale(raw: &str) -> Result<RuntimeLocale, DbErr> {
    RuntimeLocale::new(raw)
        .ok()
        .filter(|tag| tag.as_str() == raw)
        .ok_or_else(invalid)
}

fn materialize(
    prior: PreviousConfiguration,
    enabled: Vec<RuntimeLocale>,
    tenant_default: RuntimeLocale,
    fallbacks: BTreeMap<RuntimeLocale, RuntimeLocale>,
) -> Result<ChannelLocaleConfiguration, DbErr> {
    let enabled_unique: BTreeSet<_> = enabled.iter().collect();
    if prior.revision < 0
        || enabled_unique.len() != enabled.len()
        || !enabled_unique.contains(&tenant_default)
    {
        return Err(invalid());
    }
    let (locales, default_locale) = match prior.policy {
        None => (enabled.clone(), tenant_default),
        Some(policy) => {
            let configured = policy
                .locales
                .iter()
                .map(|tag| locale(tag))
                .collect::<Result<Vec<_>, _>>()?;
            let configured_default = locale(&policy.default_locale)?;
            if configured.is_empty()
                || configured.iter().collect::<BTreeSet<_>>().len() != configured.len()
                || !configured.contains(&configured_default)
            {
                return Err(invalid());
            }
            let locales = configured
                .into_iter()
                .filter(|tag| enabled_unique.contains(tag))
                .collect::<Vec<_>>();
            let default_locale = if locales.contains(&configured_default) {
                configured_default
            } else {
                locales.first().cloned().ok_or_else(invalid)?
            };
            (locales, default_locale)
        }
    };
    let fallbacks = fallbacks
        .into_iter()
        .filter(|(source, target)| locales.contains(source) && locales.contains(target))
        .collect();
    let configuration = ChannelLocaleConfiguration {
        revision: prior.revision.checked_add(1).ok_or_else(invalid)?,
        policy: ChannelLocalePolicy {
            locales,
            default_locale,
            fallbacks,
        },
    };
    configuration.validate().map_err(|_| invalid())?;
    Ok(configuration)
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let tx = manager.get_connection().begin().await?;
        let result = async {
            let backend = tx.get_database_backend();
            let mut pages = channel::Entity::find().order_by_asc(channel::Column::Id).paginate(&tx, 128);
            while let Some(channels) = pages.fetch_and_next().await? {
                for row in channels {
                    if ChannelLocaleConfiguration::from_settings(&row.settings).is_ok() {
                        continue;
                    }
                    let prior = match row.settings.get(CHANNEL_LOCALE_POLICY_KEY) {
                        Some(value) => serde_json::from_value(value.clone()).map_err(|_| invalid())?,
                        None => PreviousConfiguration { revision: 0, policy: None },
                    };
                    let parent = tx.query_one_raw(Statement::from_sql_and_values(backend,
                        "SELECT default_locale FROM tenants JOIN channels ON channels.tenant_id = tenants.id WHERE channels.id = $1",
                        [row.id.into()])).await?.ok_or_else(invalid)?;
                    let raw_default: String = parent.try_get("", "default_locale")?;
                    let default = locale(&raw_default)?;
                    let rows = tx.query_all_raw(Statement::from_sql_and_values(backend,
                        "SELECT l.locale, l.is_enabled, l.is_default, l.fallback_locale, l.policy_revision FROM tenant_locales l JOIN channels c ON c.tenant_id = l.tenant_id WHERE c.id = $1 ORDER BY l.is_default DESC, l.locale",
                        [row.id.into()])).await?;
                    let mut enabled = Vec::new();
                    let mut fallbacks = BTreeMap::new();
                    let mut all = BTreeSet::new();
                    let mut defaults = 0;
                    let mut source_revision = None;
                    if rows.is_empty() {
                        enabled.push(default.clone());
                    }
                    for language in rows {
                        let revision: i64 = language.try_get("", "policy_revision")?;
                        if revision < 0 || source_revision.is_some_and(|previous| previous != revision) { return Err(invalid()); }
                        source_revision = Some(revision);
                        let raw: String = language.try_get("", "locale")?;
                        let tag = locale(&raw)?;
                        let enabled_flag: bool = language.try_get("", "is_enabled")?;
                        let default_flag: bool = language.try_get("", "is_default")?;
                        if !all.insert(tag.clone()) || default_flag != (tag == default) || (default_flag && !enabled_flag) { return Err(invalid()); }
                        if default_flag { defaults += 1; }
                        if enabled_flag {
                            enabled.push(tag.clone());
                            if let Some(raw) = language.try_get::<Option<String>>("", "fallback_locale")? {
                                fallbacks.insert(tag, locale(&raw)?);
                            }
                        }
                    }
                    if !all.is_empty() && defaults != 1 { return Err(invalid()); }
                    let configuration = materialize(prior, enabled, default, fallbacks)?;
                    let mut settings = row.settings.clone();
                    settings.as_object_mut().ok_or_else(invalid)?.insert(CHANNEL_LOCALE_POLICY_KEY.into(), serde_json::to_value(configuration).map_err(|_| invalid())?);
                    let mut active: channel::ActiveModel = row.into();
                    active.settings = Set(settings);
                    active.update(&tx).await?;
                }
            }
            Ok::<_, DbErr>(())
        }.await;
        match result {
            Ok(()) => tx.commit().await,
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom("Independent Channel language policies cannot be represented by Tenant subsets; restore a pre-cutover backup to downgrade".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tag(raw: &str) -> RuntimeLocale {
        locale(raw).unwrap()
    }

    #[test]
    fn transfers_effective_subset_and_eligible_fallback_without_widening() {
        let policy = materialize(
            PreviousConfiguration {
                revision: 8,
                policy: Some(PreviousPolicy {
                    locales: vec!["ru".into(), "sr-Latn-RS".into(), "de".into()],
                    default_locale: "de".into(),
                }),
            },
            vec![tag("en"), tag("ru"), tag("sr-Latn-RS")],
            tag("en"),
            [(tag("sr-Latn-RS"), tag("ru")), (tag("ru"), tag("en"))]
                .into_iter()
                .collect(),
        )
        .unwrap();
        assert_eq!(policy.revision, 9);
        assert_eq!(policy.policy.locales, vec![tag("ru"), tag("sr-Latn-RS")]);
        assert_eq!(policy.policy.default_locale, tag("ru"));
        assert_eq!(
            policy.policy.fallbacks,
            [(tag("sr-Latn-RS"), tag("ru"))].into_iter().collect()
        );
        assert!(
            materialize(
                PreviousConfiguration {
                    revision: 1,
                    policy: Some(PreviousPolicy {
                        locales: vec!["de".into()],
                        default_locale: "de".into()
                    })
                },
                vec![tag("en")],
                tag("en"),
                BTreeMap::new()
            )
            .is_err()
        );
    }
    #[tokio::test]
    async fn sqlite_materializes_existing_rows_and_rolls_back_invalid_scope() {
        use sea_orm::{Database, DbBackend};
        use uuid::Uuid;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for sql in [
            "CREATE TABLE tenants (id BLOB PRIMARY KEY, default_locale TEXT NOT NULL)",
            "CREATE TABLE tenant_locales (tenant_id BLOB NOT NULL, locale TEXT NOT NULL, is_enabled BOOLEAN NOT NULL, is_default BOOLEAN NOT NULL, fallback_locale TEXT, policy_revision BIGINT NOT NULL)",
            "CREATE TABLE channels (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, slug TEXT NOT NULL, is_active BOOLEAN NOT NULL, is_default BOOLEAN NOT NULL, settings JSON NOT NULL, created_at TIMESTAMP NOT NULL, updated_at TIMESTAMP NOT NULL)",
        ] {
            db.execute_unprepared(sql).await.unwrap();
        }
        let scope = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants VALUES ($1,'en')",
            [scope.into()],
        ))
        .await
        .unwrap();
        for (tag, default, enabled, fallback) in [
            ("en", true, true, None),
            ("ru", false, true, Some("en")),
            ("sr-Latn-RS", false, true, Some("ru")),
            ("de", false, false, None),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenant_locales VALUES ($1,$2,$3,$4,$5,7)",
                [
                    scope.into(),
                    tag.into(),
                    enabled.into(),
                    default.into(),
                    fallback.into(),
                ],
            ))
            .await
            .unwrap();
        }
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let inherited = serde_json::json!({"keep":42});
        let broken = serde_json::json!({"channel_locale_policy":{"revision":3,"policy":{"locales":["de"],"default_locale":"de"}}});
        for (id, slug, settings) in [
            (first, "first", inherited.clone()),
            (second, "second", broken),
        ] {
            db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite, "INSERT INTO channels VALUES ($1,$2,$3,TRUE,FALSE,$4,CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)", [id.into(),scope.into(),slug.into(),settings.into()])).await.unwrap();
        }
        let manager = SchemaManager::new(&db);
        assert!(Migration.up(&manager).await.is_err());
        assert_eq!(
            channel::Entity::find_by_id(first)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .settings,
            inherited
        );
        let row = channel::Entity::find_by_id(second)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let mut active: channel::ActiveModel = row.into();
        active.settings = Set(
            serde_json::json!({"channel_locale_policy":{"revision":3,"policy":{"locales":["ru","sr-Latn-RS"],"default_locale":"sr-Latn-RS"}}}),
        );
        active.update(&db).await.unwrap();
        Migration.up(&manager).await.unwrap();
        let first = channel::Entity::find_by_id(first)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let second = channel::Entity::find_by_id(second)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.settings["keep"], 42);
        let first = ChannelLocaleConfiguration::from_settings(&first.settings).unwrap();
        let second = ChannelLocaleConfiguration::from_settings(&second.settings).unwrap();
        assert_eq!(
            first.policy.locales,
            vec![tag("en"), tag("ru"), tag("sr-Latn-RS")]
        );
        assert_eq!(second.revision, 4);
        assert_eq!(second.policy.default_locale, tag("sr-Latn-RS"));
        assert_eq!(
            second.policy.fallbacks,
            [(tag("sr-Latn-RS"), tag("ru"))].into_iter().collect()
        );
    }
}
