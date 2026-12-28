use rustok_api::{StorageScope, bound_table::PARTITION};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement};
use uuid::Uuid;

use crate::error::{ForumError, ForumResult};

/// The caller holds the destination topic row and counter scope. The persisted
/// allocation watermark includes positions vacated by earlier range moves.
/// Current MAX(position) alone is not a safe append boundary for read cursors.
pub(super) async fn next_moved_reply_position_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
) -> ForumResult<i64> {
    let backend = txn.get_database_backend();
    let (partition_param, topic_param) = match backend {
        DatabaseBackend::Postgres => ("$1", "$2"),
        DatabaseBackend::Sqlite => ("?", "?"),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum moved reply position allocation does not support {backend:?}"
            )));
        }
    };
    let sql = format!(
        "SELECT topic.next_reply_position, COALESCE(
            (SELECT MAX(reply.position) FROM forum_replies reply
             WHERE reply.{PARTITION} = topic.{PARTITION} AND reply.topic_id = topic.id), 0
         ) AS occupied_max FROM forum_topics topic
         WHERE topic.{PARTITION} = {partition_param} AND topic.id = {topic_param}
           AND topic.deleted_at IS NULL"
    );
    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![storage.for_adapter().into(), topic_id.into()],
        ))
        .await?
        .ok_or(ForumError::TopicNotFound(topic_id))?;
    let next: i64 = row.try_get("", "next_reply_position")?;
    let occupied_max: i64 = row.try_get("", "occupied_max")?;
    if next < 1 || next <= occupied_max {
        return Err(ForumError::Validation(
            "Forum reply position allocation watermark is inconsistent".into(),
        ));
    }
    Ok(next)
}

/// Moving a reply advances next_reply_position to position + 1 in the DB.
pub(super) fn ensure_moved_reply_position_has_successor(position: i64) -> ForumResult<()> {
    position.checked_add(1).ok_or_else(|| {
        ForumError::Validation("Forum moved reply position watermark overflow".into())
    })?;
    Ok(())
}
