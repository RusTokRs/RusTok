use rustok_api::{StorageScope, bound_table::PARTITION};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement};
use uuid::Uuid;

use crate::error::{ForumError, ForumResult};

pub(crate) async fn lock_topic_solution_scopes_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_ids: &[Uuid],
) -> ForumResult<()> {
    super::topic::lock_live_topic_rows_in_tx(txn, storage, topic_ids).await?;
    lock_solution_keys_in_tx(txn, storage, topic_ids.to_vec()).await
}

/// Use when the caller already holds the ordered parent row locks.
pub(super) async fn lock_solution_keys_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    mut ids: Vec<Uuid>,
) -> ForumResult<()> {
    ids.sort_unstable();
    ids.dedup();
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            for topic_id in ids {
                txn.execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT pg_advisory_xact_lock(hashtextextended($1, 31))",
                    vec![format!("{}:{topic_id}", storage.for_adapter()).into()],
                ))
                .await?;
            }
        }
        DatabaseBackend::Sqlite => {
            for topic_id in ids {
                txn.execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    format!(
                        r#"
                    INSERT INTO forum_topic_solution_locks ({PARTITION}, topic_id, touched_at)
                    VALUES (?, ?, CURRENT_TIMESTAMP)
                    ON CONFLICT({PARTITION}, topic_id)
                    DO UPDATE SET touched_at = CURRENT_TIMESTAMP
                    "#
                    ),
                    vec![storage.for_adapter().into(), topic_id.into()],
                ))
                .await?;
            }
        }
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic solution locking does not support database backend {backend:?}"
            )));
        }
    }
    Ok(())
}
