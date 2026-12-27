use rustok_api::{StorageScope, bound_table::PARTITION};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement};
use uuid::Uuid;

use crate::entities::forum_topic;
use crate::error::{ForumError, ForumResult};

/// Locks the non-deleted topic row used by a vote write. Lifecycle policy
/// (archived/pending/locked/closed) is applied by
/// [`super::topic_engagement_guard`] after this returns.
pub(crate) async fn lock_active_topic_vote_write_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
) -> ForumResult<forum_topic::Model> {
    let mut topics = super::topic::lock_live_topic_rows_in_tx(txn, storage, &[topic_id]).await?;
    topics.pop().ok_or(ForumError::TopicNotFound(topic_id))
}

pub(crate) async fn lock_topic_vote_scopes_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_ids: &[Uuid],
) -> ForumResult<()> {
    let mut ids = topic_ids.to_vec();
    ids.sort();
    ids.dedup();

    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            for topic_id in ids {
                txn.execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT pg_advisory_xact_lock(hashtextextended($1, 28))",
                    vec![format!("forum-topic-vote:{}:{topic_id}", storage.for_adapter()).into()],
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
                    INSERT INTO forum_topic_vote_locks (
                        {PARTITION}, topic_id, touched_at
                    ) VALUES (?, ?, CURRENT_TIMESTAMP)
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
                "Forum topic vote locking does not support database backend {backend:?}"
            )));
        }
    }
    Ok(())
}
