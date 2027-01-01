//! Shared derived-state effects of a reply crossing the public-status boundary.
//! Callers hold the category/topic/solution locks and persist the new status first.

use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;
use sea_orm::{ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::entities::{forum_reply, forum_solution};
use crate::error::{ForumError, ForumResult};
use crate::state_machine::ReplyStatus;

use super::{
    UserStatsService, category::CategoryService, reply::ReplyService, topic_facade::TopicService,
};

/// Re-reads the owner row under the existing write fence so every event
/// transport enforces the same reply visibility boundary.
pub(crate) async fn publish_topic_replied_in_tx(
    events: &TransactionalEventBus,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
    reply_id: Uuid,
) -> ForumResult<()> {
    let reply = ReplyService::find_reply_for_update_in_tx(txn, tenant_id, reply_id).await?;
    if reply.topic_id != topic_id || reply.status != ReplyStatus::Approved {
        return Err(ForumError::Validation(
            "Forum topic reply publication requires its approved owner row".into(),
        ));
    }
    events
        .publish_in_tx(
            txn,
            tenant_id,
            reply.author_id,
            DomainEvent::ForumTopicReplied {
                topic_id,
                reply_id,
                author_id: reply.author_id,
            },
        )
        .await?;
    Ok(())
}

pub(crate) async fn apply_publication_change_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    reply: &forum_reply::Model,
    became_public: bool,
) -> ForumResult<Uuid> {
    let solution_delta = if !became_public {
        let removed = forum_solution::Entity::delete_many()
            .filter(
                crate::services::storage_scope(tenant_id)?.predicate::<forum_solution::Entity>(),
            )
            .filter(forum_solution::Column::TopicId.eq(reply.topic_id))
            .filter(forum_solution::Column::ReplyId.eq(reply.id))
            .exec(txn)
            .await?;
        if removed.rows_affected > 0 { -1 } else { 0 }
    } else {
        0
    };
    let delta = if became_public { 1 } else { -1 };
    let topic =
        TopicService::adjust_reply_count_in_tx(txn, tenant_id, reply.topic_id, delta).await?;
    // Archived topics retain their own approved-reply count, but have already
    // released their category/member contribution. Deleting a reply there must
    // not release those aggregates a second time.
    if topic.status == crate::state_machine::TopicStatus::Archived {
        return Ok(topic.category_id);
    }
    CategoryService::adjust_counters_in_tx(
        txn,
        crate::services::storage_scope(tenant_id)?,
        topic.category_id,
        0,
        delta,
    )
    .await?;
    // One statistics write: its guard recalculates every counter. Separate
    // solution/reply decrements would recalculate reply_count twice and reject
    // the second decrement when the author's last public reply was the solution.
    UserStatsService::adjust_reply_publication_counts_in_tx(
        txn,
        tenant_id,
        reply.author_id,
        delta,
        solution_delta,
    )
    .await?;
    Ok(topic.category_id)
}
