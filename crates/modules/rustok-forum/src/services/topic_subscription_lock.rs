use rustok_api::{StorageScope, bound_table::PARTITION};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement};
use uuid::Uuid;

use crate::entities::forum_topic;
use crate::error::{ForumError, ForumResult};
use crate::state_machine::TopicStatus;

pub(crate) async fn lock_active_topic_subscription_write_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
) -> ForumResult<forum_topic::Model> {
    let mut topics = super::topic::lock_live_topic_rows_in_tx(txn, storage, &[topic_id]).await?;
    let topic = topics.pop().ok_or(ForumError::TopicNotFound(topic_id))?;
    if topic.status == TopicStatus::Archived {
        return Err(ForumError::Validation(
            "Forum topic subscriptions cannot be changed after topic archival".to_string(),
        ));
    }
    Ok(topic)
}

pub(crate) async fn lock_topic_subscription_scopes_in_tx(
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
                    "SELECT pg_advisory_xact_lock(hashtextextended($1, 22))",
                    vec![
                        format!(
                            "forum-topic-subscription:{}:{topic_id}",
                            storage.for_adapter()
                        )
                        .into(),
                    ],
                ))
                .await?;
            }
        }
        DatabaseBackend::Sqlite => {
            for topic_id in ids {
                // Acquire SQLite's writer lock even if the topic is absent,
                // but never insert a scope row whose topic FK would fail.
                // Blind clears must not distinguish missing from hidden targets.
                txn.execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    format!(
                        r#"
                    INSERT INTO forum_topic_subscription_locks (
                        {PARTITION}, topic_id, touched_at
                    )
                    SELECT {PARTITION}, id, CURRENT_TIMESTAMP
                    FROM forum_topics
                    WHERE {PARTITION} = ? AND id = ?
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
                "Forum topic subscription locking does not support database backend {backend:?}"
            )));
        }
    }
    Ok(())
}
