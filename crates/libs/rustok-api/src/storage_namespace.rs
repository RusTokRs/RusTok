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

/// Admit an exact active base storage namespace for a fresh owner mutation.
/// Acquire before lower-ranked owner locks. This is a physical lifecycle
/// fence, not a tenancy-routing or language policy, and grants no actor rights.
/// PostgreSQL shares the parent until commit; SQLite reserves its writer
/// without touching a row or firing row triggers before observing identity.
pub async fn lock_active_storage_namespace(
    txn: &DatabaseTransaction,
    namespace_id: Uuid,
) -> Result<bool, DbErr> {
    if namespace_id.is_nil() {
        return Ok(false);
    }
    match txn.get_database_backend() {
        DbBackend::Postgres => Ok(txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT id FROM tenants WHERE id = $1 AND is_active = TRUE FOR SHARE",
                [namespace_id.into()],
            ))
            .await?
            .is_some()),
        DbBackend::Sqlite => {
            // Match the physical namespace identity across canonical stored
            // BLOB and historical UUID text forms. Ambiguity is corruption,
            // never a reason to choose whichever row happens to be active.
            txn.execute_unprepared("UPDATE tenants SET updated_at = updated_at WHERE 0")
                .await?;
            let rows = txn
                .query_all_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "SELECT is_active FROM tenants WHERE id COLLATE NOCASE IN (?1, ?2, ?3) LIMIT 2",
                    [
                        namespace_id.into(),
                        namespace_id.to_string().into(),
                        namespace_id.simple().to_string().into(),
                    ],
                ))
                .await?;
            match rows.as_slice() {
                [] => Ok(false),
                [row] => row.try_get("", "is_active"),
                _ => Err(DbErr::Custom("Ambiguous storage namespace identity".into())),
            }
        }
        _ => Err(DbErr::Custom(
            "active storage namespace fence backend unsupported".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, TransactionTrait};

    #[tokio::test]
    async fn active_namespace_fence_is_exact_and_does_not_touch_row() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id BLOB PRIMARY KEY, is_active BOOLEAN NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE touched (id BLOB);
             CREATE TRIGGER tenant_touch AFTER UPDATE ON tenants BEGIN INSERT INTO touched VALUES (NEW.id); END;",
        ).await.unwrap();
        let active = Uuid::new_v4();
        let inactive = Uuid::new_v4();
        for (id, enabled) in [(active, true), (inactive, false)] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants VALUES (?1, ?2, 'original')",
                [id.into(), enabled.into()],
            ))
            .await
            .unwrap();
        }
        let tx = db.begin().await.unwrap();
        assert!(lock_active_storage_namespace(&tx, active).await.unwrap());
        assert!(!lock_active_storage_namespace(&tx, inactive).await.unwrap());
        assert!(
            !lock_active_storage_namespace(&tx, Uuid::new_v4())
                .await
                .unwrap()
        );
        assert!(
            !lock_active_storage_namespace(&tx, Uuid::nil())
                .await
                .unwrap()
        );
        assert!(
            tx.query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT id FROM touched"
            ))
            .await
            .unwrap()
            .is_none()
        );
        tx.commit().await.unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants VALUES (?1, 1, 'original')",
            [active.simple().to_string().into()],
        ))
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        assert!(lock_active_storage_namespace(&tx, active).await.is_err());
        tx.rollback().await.unwrap();
    }
}
