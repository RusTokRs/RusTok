use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement};
use uuid::Uuid;

/// Check the result of a no-op SQLite write used to acquire the
/// transaction's writer against a read of the same scoped row. Callers must
/// do both in the same transaction with identical selection predicates.
pub fn verify_sqlite_lock_observation<T>(
    affected: u64,
    observed: Option<T>,
) -> Result<Option<T>, DbErr> {
    match (affected, observed) {
        (0, None) => Ok(None),
        (1, Some(row)) => Ok(Some(row)),
        _ => Err(DbErr::Custom(
            "SQLite auth write probe disagrees with its scoped row observation".into(),
        )),
    }
}

/// Acquire the shared auth tenant-admission fence for the lifetime of a
/// caller-owned transaction. Missing, inactive, and nil tenants fail closed.
///
/// PostgreSQL takes a shared row lock; SQLite uses a no-op update to reserve
/// its writer before any identity or credential mutation. The helper is shared
/// by lifecycle, invitation, administrative, and bootstrap writers.
#[tracing::instrument(skip(tx), fields(tenant_id = %tenant_id))]
pub async fn lock_active_auth_tenant(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
) -> Result<bool, DbErr> {
    lock_active_auth_tenant_with_mode(tx, tenant_id, false).await
}

/// Block new shared admissions while replacing tenant role grants and
/// retiring affected delegation. Acquire this before any lower-ranked lock;
/// no caller may upgrade an already-held shared admission to this mode.
pub async fn lock_active_auth_tenant_for_delegation_revocation(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
) -> Result<bool, DbErr> {
    lock_active_auth_tenant_with_mode(tx, tenant_id, true).await
}

async fn lock_active_auth_tenant_with_mode(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    exclusive: bool,
) -> Result<bool, DbErr> {
    if tenant_id.is_nil() {
        return Ok(false);
    }

    match tx.get_database_backend() {
        DbBackend::Postgres => Ok(tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                if exclusive {
                    "SELECT id FROM tenants WHERE id = $1 AND is_active = TRUE FOR NO KEY UPDATE"
                } else {
                    "SELECT id FROM tenants WHERE id = $1 AND is_active = TRUE FOR SHARE"
                },
                [tenant_id.into()],
            ))
            .await?
            .is_some()),
        DbBackend::Sqlite => {
            let result = tx
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "UPDATE tenants SET updated_at = updated_at WHERE id = ?1 AND is_active = 1",
                    [tenant_id.into()],
                ))
                .await?;
            let observed = tx
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "SELECT id FROM tenants WHERE id = ?1 AND is_active = 1",
                    [tenant_id.into()],
                ))
                .await?;
            Ok(verify_sqlite_lock_observation(result.rows_affected(), observed)?.is_some())
        }
        _ => Err(DbErr::Custom(
            "unsupported auth tenant fence backend".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{lock_active_auth_tenant, verify_sqlite_lock_observation};
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait};
    use uuid::Uuid;

    #[test]
    fn sqlite_lock_result_requires_agreement_between_write_and_read() {
        assert_eq!(verify_sqlite_lock_observation(0, None::<()>).unwrap(), None);
        assert_eq!(
            verify_sqlite_lock_observation(1, Some(())).unwrap(),
            Some(())
        );
        assert!(verify_sqlite_lock_observation(0, Some(())).is_err());
        assert!(verify_sqlite_lock_observation(1, None::<()>).is_err());
        assert!(verify_sqlite_lock_observation(2, Some(())).is_err());
    }

    #[tokio::test]
    async fn shared_tenant_fence_admits_only_active_tenants() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");
        db.execute_unprepared(
            "CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL, is_active BOOLEAN NOT NULL, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP)",
        )
        .await
        .expect("create tenant table");

        let tenant_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id, is_active) VALUES (?1, TRUE)",
            [tenant_id.into()],
        ))
        .await
        .expect("insert active tenant");

        let tx = db.begin().await.expect("begin active tenant transaction");
        assert!(
            lock_active_auth_tenant(&tx, tenant_id)
                .await
                .expect("active tenant lock")
        );
        tx.commit().await.expect("commit active tenant lock");

        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE tenants SET is_active = FALSE WHERE id = ?1",
            [tenant_id.into()],
        ))
        .await
        .expect("deactivate tenant");

        let tx = db.begin().await.expect("begin inactive tenant transaction");
        assert!(
            !lock_active_auth_tenant(&tx, tenant_id)
                .await
                .expect("inactive tenant rejected")
        );
        assert!(
            !lock_active_auth_tenant(&tx, Uuid::new_v4())
                .await
                .expect("missing tenant rejected")
        );
        assert!(
            !lock_active_auth_tenant(&tx, Uuid::nil())
                .await
                .expect("nil tenant rejected")
        );
        tx.rollback().await.expect("rollback inactive transaction");
    }
}
