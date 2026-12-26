//! Public embedded contract for the base platform storage namespace.
//! The base schema has a namespace even in a single-site deployment.
//! These helpers do not select a workspace, grant membership, admit an
//! authenticated principal or mutate the project identity.

use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NamespaceLockWait {
    Wait,
    NoWait,
}

/// Pin an exact existing namespace FK parent on the caller's transaction.
/// PostgreSQL only: does not acquire a stronger active-tenant business
/// admission. SQLite writers retain their existing single-writer fence.
/// Use NoWait when the caller already holds lower-ranked resource locks.
pub async fn pin_storage_namespace(
    txn: &DatabaseTransaction,
    namespace_id: Uuid,
    wait: NamespaceLockWait,
) -> Result<bool, DbErr> {
    if namespace_id.is_nil() {
        return Ok(false);
    }
    if txn.get_database_backend() != DbBackend::Postgres {
        return Err(DbErr::Custom(
            "namespace parent pin requires PostgreSQL".into(),
        ));
    }
    let query = match wait {
        NamespaceLockWait::Wait => "SELECT id FROM tenants WHERE id = $1 FOR KEY SHARE",
        NamespaceLockWait::NoWait => "SELECT id FROM tenants WHERE id = $1 FOR KEY SHARE NOWAIT",
    };
    Ok(txn
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            query,
            [namespace_id.into()],
        ))
        .await?
        .is_some())
}

/// Read the recorded display fallback from the exact base namespace in the
/// caller's snapshot. The caller may already have a host-resolved locale;
/// this compatibility read is used only when that projection is absent.
/// No locale policy or tenant business operations are performed here.
pub async fn read_namespace_default_locale_on(
    db: &impl ConnectionTrait,
    namespace_id: Uuid,
) -> Result<Option<String>, DbErr> {
    if namespace_id.is_nil() {
        return Ok(None);
    }
    let backend = db.get_database_backend();
    if backend == DbBackend::Sqlite {
        // Older installations stored canonical UUID text and newer writers
        // can use native blobs. Refuse conflicting representations.
        let mut rows = db.query_all_raw(Statement::from_sql_and_values(
            backend,
            "SELECT default_locale FROM tenants WHERE id COLLATE NOCASE IN (?1, ?2, ?3) LIMIT 2",
            [namespace_id.into(), namespace_id.to_string().into(), namespace_id.simple().to_string().into()],
        )).await?;
        if rows.len() > 1 {
            return Err(DbErr::Custom("Ambiguous storage identity".into()));
        }
        return rows
            .pop()
            .map(|row| row.try_get("", "default_locale"))
            .transpose();
    }
    let sql = match backend {
        DbBackend::Postgres => "SELECT default_locale FROM tenants WHERE id = $1",
        DbBackend::MySql => "SELECT default_locale FROM tenants WHERE id = ?",
        _ => {
            return Err(DbErr::Custom(
                "namespace locale read backend unsupported".into(),
            ));
        }
    };
    db.query_one_raw(Statement::from_sql_and_values(
        backend,
        sql,
        [namespace_id.into()],
    ))
    .await?
    .map(|row| row.try_get("", "default_locale"))
    .transpose()
}

/// Display-only compatibility for records without a language snapshot.
/// Missing display data may use the platform language. Storage failures
/// cannot be interpreted as permission to select another project.
pub async fn display_locale_on(
    db: &impl ConnectionTrait,
    namespace_id: Uuid,
) -> Result<String, DbErr> {
    Ok(read_namespace_default_locale_on(db, namespace_id)
        .await?
        .as_deref()
        .and_then(crate::normalize_locale_tag)
        .unwrap_or_else(|| crate::PLATFORM_FALLBACK_LOCALE.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[tokio::test]
    async fn namespace_locale_is_exact_and_missing_is_not_a_fallback() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id TEXT PRIMARY KEY, default_locale TEXT NOT NULL)",
        )
        .await
        .unwrap();
        let namespace = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id, default_locale) VALUES (?1, 'ru')",
            [namespace.into()],
        ))
        .await
        .unwrap();
        assert_eq!(
            read_namespace_default_locale_on(&db, namespace)
                .await
                .unwrap(),
            Some("ru".into())
        );
        assert_eq!(
            read_namespace_default_locale_on(&db, Uuid::new_v4())
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            read_namespace_default_locale_on(&db, Uuid::nil())
                .await
                .unwrap(),
            None
        );
    }
}
