//! Global permanent purpose classification, not a credential grant.
use super::StorageCredentialIssuance;
use crate::backend::SupportedBackend;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, Statement};

fn invalid() -> DbErr {
    DbErr::Custom("storage IAM principal purpose is missing or incompatible".into())
}

pub(super) async fn visibility(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
) -> Result<(), DbErr> {
    if backend == SupportedBackend::Postgres {
        let row = tx.query_one_raw(Statement::from_string(backend.db_backend(),
            "SELECT row_security_active('module_artifact_storage_principal_purposes'::regclass)
                OR row_security_active('module_artifact_storage_principals'::regclass)
                OR row_security_active('module_artifact_storage_principal_retirements'::regclass) AS incomplete",
        )).await?.ok_or_else(invalid)?;
        if row.try_get::<bool>("", "incomplete")? {
            return Err(invalid());
        }
    }
    Ok(())
}

async fn purpose(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    identity: &str,
) -> Result<Option<String>, DbErr> {
    if !crate::installation::valid_digest(identity) {
        return Err(invalid());
    }
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT purpose FROM module_artifact_storage_principal_purposes WHERE identity_digest={}",backend.placeholder(1)),
        vec![identity.to_owned().into()],
    )).await?;
    row.map(|row| row.try_get::<String>("", "purpose"))
        .transpose()
        .map_err(DbErr::from)
}

pub(super) async fn claim(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    identity: &str,
    kind: &str,
) -> Result<(), DbErr> {
    match purpose(tx, backend, identity).await? {
        Some(existing) if existing == kind => return Ok(()),
        Some(_) => return Err(invalid()),
        None => {}
    }
    // A concurrent first registration can win the unique key. Fail closed
    // rather than retrying the enclosing admission or provider operation.
    let inserted = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_storage_principal_purposes
            (identity_digest,purpose) VALUES ({},{})",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![identity.to_owned().into(), kind.to_owned().into()],
        ))
        .await?;
    if inserted.rows_affected() != 1 {
        return Err(invalid());
    }
    Ok(())
}

pub(crate) async fn bind_restore_pair_on(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    cleanup: &str,
    issuer: &str,
) -> Result<(), DbErr> {
    visibility(tx, backend).await?;
    if cleanup == issuer {
        return Err(invalid());
    }
    // Both identities must be in the authenticated inventory and not revoked.
    super::principal_history::require_allowed_on(tx, backend, cleanup, "restore_cleanup").await?;
    super::principal_history::require_allowed_on(tx, backend, issuer, "restore_issuer").await
}

pub(super) async fn bind_generation_issuer_on(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &StorageCredentialIssuance,
    target: &str,
    issuer: &str,
) -> Result<(), DbErr> {
    visibility(tx, backend).await?;
    if target == issuer || purpose(tx, backend, target).await?.as_deref() != Some("generation") {
        return Err(invalid());
    }
    let p = backend.placeholder_prefix();
    let row=tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT identity_digest FROM module_artifact_storage_principals p
            WHERE p.principal_id={p}1 AND p.drain_id={p}2 AND p.plan_id={p}3
            AND p.purpose='generation'
            AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements r WHERE r.principal_id=p.principal_id)"),
        vec![backend.uuid_value(request.principal_id),backend.uuid_value(request.drain_id),backend.uuid_value(request.plan_id)],
    )).await?.ok_or_else(invalid)?;
    if row.try_get::<String>("", "identity_digest")? != target {
        return Err(invalid());
    }
    super::principal_history::require_allowed_on(tx, backend, target, "generation").await?;
    super::principal_history::require_allowed_on(tx, backend, issuer, "generation_issuer").await
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, TransactionTrait};
    use sea_orm_migration::prelude::SchemaManager;

    #[tokio::test]
    async fn migration_and_cross_purpose_claims_are_permanent() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE module_artifact_storage_principals
            (principal_id TEXT PRIMARY KEY,identity_digest TEXT UNIQUE,purpose TEXT);
            CREATE TABLE module_artifact_storage_principal_retirements(principal_id TEXT PRIMARY KEY)")
            .await.unwrap();
        let legacy = format!("sha256:{}", "a".repeat(64));
        let generation = format!("sha256:{}", "b".repeat(64));
        let cleanup = format!("sha256:{}", "c".repeat(64));
        let issuer = format!("sha256:{}", "d".repeat(64));
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO module_artifact_storage_principals VALUES ('legacy',?,'legacy')",
            vec![legacy.clone().into()],
        ))
        .await
        .unwrap();
        crate::migrations::migrations()
            .into_iter()
            .find(|m| m.name() == "m20261212_000319_storage_principal_purposes")
            .unwrap()
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO module_artifact_storage_principals VALUES ('generation',?,'generation')",
            vec![generation.clone().into()],
        ))
        .await
        .unwrap();
        let backend = SupportedBackend::Sqlite;
        let tx = db.begin().await.unwrap();
        assert!(
            claim(&tx, backend, &legacy, "restore_cleanup")
                .await
                .is_err()
        );
        claim(&tx, backend, &cleanup, "restore_cleanup")
            .await
            .unwrap();
        assert!(
            claim(&tx, backend, &generation, "restore_issuer")
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        let tx = db.begin().await.unwrap();
        assert!(purpose(&tx, backend, &cleanup).await.unwrap().is_none());
        claim(&tx, backend, &cleanup, "restore_cleanup")
            .await
            .unwrap();
        claim(&tx, backend, &issuer, "restore_issuer")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let tx = db.begin().await.unwrap();
        claim(&tx, backend, &cleanup, "restore_cleanup")
            .await
            .unwrap();
        assert!(
            claim(&tx, backend, &issuer, "restore_cleanup")
                .await
                .is_err()
        );
        assert!(
            claim(&tx, backend, &issuer, "generation_issuer")
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                "INSERT INTO module_artifact_storage_principals VALUES ('alias',?,'generation')",
                vec![cleanup.into()]
            ))
            .await
            .is_err()
        );
        for sql in [
            "DELETE FROM module_artifact_storage_principal_purposes",
            "UPDATE module_artifact_storage_principal_purposes SET purpose='legacy'",
            "INSERT OR REPLACE INTO module_artifact_storage_principal_purposes SELECT * FROM module_artifact_storage_principal_purposes",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err());
        }
    }
}
