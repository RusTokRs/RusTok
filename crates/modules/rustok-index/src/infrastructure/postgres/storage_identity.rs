use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum IndexStorageIdentityError {
    #[error("the Index storage identity or schema does not match the configured destination")]
    Mismatch,
    #[error("the Index storage identity could not be verified")]
    Storage(#[source] DbErr),
}

/// Verify the provisioned destination and hold its identity row in the same
/// transaction as writes. Refuse fallback or shadow tables on the search path.
pub async fn lock_index_storage_identity(
    tx: &DatabaseTransaction,
    expected: Uuid,
) -> Result<(), IndexStorageIdentityError> {
    check_index_storage_identity(tx, expected, "FOR SHARE").await
}

/// Verify one expected destination without locking it. The caller must use a
/// PostgreSQL transaction with one fixed snapshot for verification and reads.
pub async fn verify_index_storage_identity_in_snapshot(
    tx: &DatabaseTransaction,
    expected: Uuid,
) -> Result<(), IndexStorageIdentityError> {
    check_index_storage_identity(
        tx,
        expected,
        "AND current_setting('transaction_isolation') IN ('repeatable read', 'serializable')",
    )
    .await
}

async fn check_index_storage_identity(
    tx: &DatabaseTransaction,
    expected: Uuid,
    suffix: &str,
) -> Result<(), IndexStorageIdentityError> {
    if expected.is_nil() || !matches!(tx.get_database_backend(), DbBackend::Postgres) {
        return Err(IndexStorageIdentityError::Mismatch);
    }
    let row = tx
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT storage_id FROM index_storage_identity
         WHERE singleton AND storage_id = $1
           AND NOT EXISTS (
                SELECT 1
                FROM unnest(ARRAY['index_storage_identity', 'index_schemas', 'index_inbox',
                                  'index_entities', 'index_links']) AS expected_table(name)
                WHERE to_regclass(name) IS NULL
                   OR to_regclass(name) IS DISTINCT FROM
                      to_regclass(format('%I.%I', current_schema(), name))
           )
         {suffix}"
            ),
            [expected.into()],
        ))
        .await
        .map_err(IndexStorageIdentityError::Storage)?;
    row.map(|_| ()).ok_or(IndexStorageIdentityError::Mismatch)
}
