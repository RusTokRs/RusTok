use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveValue::{NotSet, Set},
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction,
    EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Statement,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{
    Action, Resource, StorageScope,
    bound_table::{PARTITION, begin_storage_write},
};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;

use crate::entities::{
    forum_category, forum_domain_event, forum_reply, forum_solution, forum_topic,
    forum_topic_move_operation,
};
use crate::error::{ForumError, ForumResult};
use crate::state_machine::{ReplyStatus, TopicStatus};

use super::category_audience::load_category_audience_policy_with_port;
use super::category_audience::lock_category_tree_in_tx;
use super::category_lifecycle::ensure_category_tree_target_is_active_in_tx;
use super::counter_lock::lock_counter_scopes_in_tx;
use super::projection_invalidation::{
    publish_forum_category_projection_in_tx, publish_forum_topic_projection_in_tx,
};
use super::rbac::enforce_scope;
use super::topic_audience::load_policy_for_topic_with_port;

pub const MAX_FORUM_TOPIC_MOVE_REASON_LEN: usize = 500;
const FORUM_TOPIC_MOVED_EVENT_TYPE: &str = "forum.topic.moved";
const FORUM_TOPIC_MOVED_AGGREGATE_TYPE: &str = "forum_topic";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveForumTopicInput {
    pub operation_id: Uuid,
    pub target_category_id: Uuid,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForumTopicMoveResult {
    pub operation_id: Uuid,
    pub event_id: Uuid,
    pub topic_id: Uuid,
    pub source_category_id: Uuid,
    pub target_category_id: Uuid,
    pub actor_id: Uuid,
    pub reason: String,
    pub published_reply_count: i32,
    pub moved_at: DateTime<Utc>,
}

/// Idempotent owner command for moving one active topic between active categories.
///
/// The command serializes topic moves in the admitted storage, transfers category
/// counters, revalidates the current solution and effective audience structure,
/// appends one immutable operation receipt and one Forum-local semantic event,
/// then publishes topic/source/target projection invalidations in the same
/// transaction. Reusing the same operation ID with the same command returns the
/// original result; any payload or actor drift fails closed.
pub struct ForumTopicMoveService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    storage: StorageScope,
}

impl ForumTopicMoveService {
    pub fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        storage: StorageScope,
    ) -> Self {
        Self {
            db,
            event_bus,
            taxonomy_port: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
            storage,
        }
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.taxonomy_port = port;
        self
    }

    #[instrument(skip(self, security, input))]
    pub async fn move_topic(
        &self,
        topic_id: Uuid,
        security: SecurityContext,
        input: MoveForumTopicInput,
    ) -> ForumResult<ForumTopicMoveResult> {
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;
        let actor_id = security.user_id.ok_or_else(|| {
            ForumError::Validation("Forum topic move requires a human actor".to_string())
        })?;
        let reason = validate_move_input(topic_id, actor_id, &input)?;
        let storage = self.storage;

        let txn = begin_storage_write(&self.db).await?;
        lock_topic_move_in_tx(&txn, storage).await?;

        let receipt = storage
            .rows::<forum_topic_move_operation::Entity>()
            .filter(forum_topic_move_operation::Column::OperationId.eq(input.operation_id));
        if let Some(existing) = receipt.clone().one(&txn).await? {
            if existing.topic_id != topic_id
                || existing.target_category_id != input.target_category_id
                || existing.actor_id != actor_id
                || existing.reason != reason
            {
                return Err(ForumError::TopicMoveOperationConflict(input.operation_id));
            }
            validate_existing_semantic_event_in_tx(&txn, storage, &existing).await?;
            txn.commit().await?;
            return Ok(operation_to_result(existing));
        }

        // Match delete/restore: lock the hierarchy before any topic/counter row.
        // Exact receipt replay above intentionally does not consult current policy.
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        let live_topic =
            super::topic::live_topic_rows(storage).filter(forum_topic::Column::Id.eq(topic_id));
        let preliminary = live_topic
            .clone()
            .one(&txn)
            .await?
            .ok_or(ForumError::TopicNotFound(topic_id))?;
        lock_counter_scopes_in_tx(
            &txn,
            storage.for_adapter(),
            &[preliminary.category_id, input.target_category_id],
            &[topic_id],
        )
        .await?;
        let live_topic = if txn.get_database_backend() == DatabaseBackend::Postgres {
            live_topic.lock_exclusive()
        } else {
            live_topic
        };
        let topic = live_topic
            .one(&txn)
            .await?
            .ok_or(ForumError::TopicNotFound(topic_id))?;
        if topic.category_id != preliminary.category_id {
            return Err(ForumError::Validation(
                "Forum topic move category changed concurrently".into(),
            ));
        }
        if topic.status == TopicStatus::Archived {
            return Err(ForumError::TopicArchived);
        }
        if topic.category_id == input.target_category_id {
            return Err(ForumError::Validation(
                "Forum topic is already assigned to the target category".to_string(),
            ));
        }
        if topic.reply_count < 0 {
            return Err(ForumError::Validation(
                "Forum topic contains an invalid published reply count".to_string(),
            ));
        }
        // Move carries the topic's stored reply count into the target
        // category. Fail closed when the stored counter disagrees with the
        // authoritative approved rows (merge does the same), otherwise any
        // existing drift would leak across categories unnoticeably.
        let actual_approved_count = storage
            .rows::<forum_reply::Entity>()
            .filter(forum_reply::Column::TopicId.eq(topic_id))
            .filter(forum_reply::Column::Status.eq(ReplyStatus::Approved))
            .count(&txn)
            .await?;
        let actual_approved_count = i32::try_from(actual_approved_count).map_err(|_| {
            ForumError::Validation(
                "Forum topic published reply count exceeds supported range".to_string(),
            )
        })?;
        if actual_approved_count != topic.reply_count {
            return Err(ForumError::Validation(
                "Forum topic published reply counter is inconsistent".to_string(),
            ));
        }

        let (source_category, target_category) =
            lock_categories_in_tx(&txn, storage, topic.category_id, input.target_category_id)
                .await?;
        super::topic_solution_lock::lock_topic_solution_scopes_in_tx(&txn, storage, &[topic_id])
            .await?;
        ensure_category_active_in_tx(
            self.taxonomy_port.as_ref(),
            &txn,
            storage,
            topic.category_id,
        )
        .await?;
        ensure_category_active_in_tx(
            self.taxonomy_port.as_ref(),
            &txn,
            storage,
            input.target_category_id,
        )
        .await?;
        validate_solution_in_tx(&txn, storage, topic_id).await?;
        load_category_audience_policy_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage.for_adapter(),
            input.target_category_id,
        )
        .await?;

        let now = Utc::now();
        let source_category_id = topic.category_id;
        let mut active: forum_topic::ActiveModel = topic.into();
        active.category_id = Set(input.target_category_id);
        active.updated_at = Set(now.into());
        let moved_topic = forum_topic::Entity::update(active)
            .validate()?
            .filter(storage.predicate::<forum_topic::Entity>())
            .exec(&txn)
            .await?;
        load_policy_for_topic_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage.for_adapter(),
            &moved_topic,
        )
        .await?;

        transfer_category_counters_in_tx(
            &txn,
            storage,
            source_category,
            target_category,
            moved_topic.reply_count,
            now,
        )
        .await?;

        let event_payload = topic_moved_payload(
            input.operation_id,
            topic_id,
            source_category_id,
            input.target_category_id,
            moved_topic.reply_count,
            &reason,
        );
        crate::services::event::append_event(
            &txn,
            storage,
            forum_domain_event::ActiveModel {
                sequence_no: NotSet,
                event_id: Set(input.operation_id),
                aggregate_type: Set(FORUM_TOPIC_MOVED_AGGREGATE_TYPE.to_string()),
                aggregate_id: Set(topic_id),
                event_type: Set(FORUM_TOPIC_MOVED_EVENT_TYPE.to_string()),
                schema_version: Set(1),
                actor_id: Set(Some(actor_id)),
                payload: Set(event_payload),
                created_at: Set(now.into()),
            },
        )
        .await?;

        storage
            .insert_on::<forum_topic_move_operation::Entity>(
                &txn,
                [forum_topic_move_operation::Model {
                    operation_id: input.operation_id,
                    topic_id,
                    source_category_id,
                    target_category_id: input.target_category_id,
                    actor_id,
                    reason,
                    published_reply_count: moved_topic.reply_count,
                    event_id: input.operation_id,
                    moved_at: now.into(),
                }],
            )
            .await?;
        // Return the database's timestamp precision on the initial call too.
        let operation = receipt.one(&txn).await?.ok_or_else(|| {
            ForumError::Validation("Forum topic move receipt is missing after insert".into())
        })?;

        publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            storage,
            Some(actor_id),
            topic_id,
        )
        .await?;
        publish_forum_category_projection_in_tx(
            &self.event_bus,
            &txn,
            storage,
            Some(actor_id),
            source_category_id,
        )
        .await?;
        publish_forum_category_projection_in_tx(
            &self.event_bus,
            &txn,
            storage,
            Some(actor_id),
            input.target_category_id,
        )
        .await?;

        txn.commit().await?;
        Ok(operation_to_result(operation))
    }
}

fn validate_move_input(
    topic_id: Uuid,
    actor_id: Uuid,
    input: &MoveForumTopicInput,
) -> ForumResult<String> {
    for (label, value) in [
        ("topic", topic_id),
        ("operation", input.operation_id),
        ("target category", input.target_category_id),
        ("actor", actor_id),
    ] {
        if value.is_nil() {
            return Err(ForumError::Validation(format!(
                "Forum topic move {label} must not be nil"
            )));
        }
    }
    let reason = input.reason.trim();
    if reason.is_empty() {
        return Err(ForumError::Validation(
            "Forum topic move reason must not be empty".to_string(),
        ));
    }
    if reason.chars().count() > MAX_FORUM_TOPIC_MOVE_REASON_LEN {
        return Err(ForumError::Validation(format!(
            "Forum topic move reason must not exceed {MAX_FORUM_TOPIC_MOVE_REASON_LEN} characters"
        )));
    }
    if reason.chars().any(char::is_control) {
        return Err(ForumError::Validation(
            "Forum topic move reason must not contain control characters".to_string(),
        ));
    }
    Ok(reason.to_string())
}

async fn lock_topic_move_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
) -> ForumResult<()> {
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            // Serialize receipt creation only. The command acquires the shared
            // hierarchy scope explicitly after immutable receipt replay.
            txn.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 21))",
                vec![format!("forum-topic-move:{}", storage.for_adapter()).into()],
            ))
            .await?;
            Ok(())
        }
        DatabaseBackend::Sqlite => {
            txn.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                format!(
                    r#"
                    INSERT INTO forum_topic_move_locks ({PARTITION}, touched_at)
                    VALUES (?, CURRENT_TIMESTAMP)
                    ON CONFLICT({PARTITION}) DO UPDATE SET touched_at = CURRENT_TIMESTAMP
                    "#
                ),
                vec![storage.for_adapter().into()],
            ))
            .await?;
            Ok(())
        }
        backend => Err(ForumError::Validation(format!(
            "Forum topic move does not support database backend {backend:?}"
        ))),
    }
}

async fn lock_categories_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    source_id: Uuid,
    target_id: Uuid,
) -> ForumResult<(forum_category::Model, forum_category::Model)> {
    let query = storage
        .rows::<forum_category::Entity>()
        .filter(forum_category::Column::Id.is_in([source_id, target_id]))
        .order_by_asc(forum_category::Column::Id);
    let query = if txn.get_database_backend() == DatabaseBackend::Postgres {
        query.lock_exclusive()
    } else {
        query
    };
    let mut by_id = query.all(txn).await?;
    let target = by_id
        .iter()
        .position(|category| category.id == target_id)
        .map(|index| by_id.swap_remove(index))
        .ok_or(ForumError::CategoryNotFound(target_id))?;
    let source = by_id.pop().ok_or(ForumError::CategoryNotFound(source_id))?;
    Ok((source, target))
}

async fn ensure_category_active_in_tx(
    port: &dyn crate::ForumTaxonomyPort,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<()> {
    ensure_category_tree_target_is_active_in_tx(port, txn, storage.for_adapter(), category_id).await
}

async fn validate_solution_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
) -> ForumResult<()> {
    let Some(solution) = storage
        .rows::<forum_solution::Entity>()
        .filter(forum_solution::Column::TopicId.eq(topic_id))
        .one(txn)
        .await?
    else {
        return Ok(());
    };
    let reply = storage
        .rows::<forum_reply::Entity>()
        .filter(forum_reply::Column::Id.eq(solution.reply_id))
        .filter(forum_reply::Column::TopicId.eq(topic_id))
        .one(txn)
        .await?;
    if !reply.is_some_and(|reply| reply.status == ReplyStatus::Approved) {
        return Err(ForumError::Validation(
            "Forum topic move requires a valid approved solution owned by the topic".to_string(),
        ));
    }
    Ok(())
}

async fn transfer_category_counters_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    source: forum_category::Model,
    target: forum_category::Model,
    published_reply_count: i32,
    now: DateTime<Utc>,
) -> ForumResult<()> {
    if published_reply_count < 0 {
        return Err(ForumError::Validation(
            "Forum topic move published reply count must not be negative".to_string(),
        ));
    }
    if source.topic_count <= 0
        || source.reply_count < published_reply_count
        || target.topic_count < 0
        || target.reply_count < 0
    {
        return Err(ForumError::Validation(
            "Forum topic move category counters are inconsistent".to_string(),
        ));
    }

    let source_topic_count = source.topic_count.checked_sub(1).ok_or_else(|| {
        ForumError::Validation("Forum source category topic counter is inconsistent".to_string())
    })?;
    let source_reply_count = source
        .reply_count
        .checked_sub(published_reply_count)
        .ok_or_else(|| {
            ForumError::Validation(
                "Forum source category reply counter is inconsistent".to_string(),
            )
        })?;
    let target_topic_count = target.topic_count.checked_add(1).ok_or_else(|| {
        ForumError::Validation("Forum target category topic counter overflow".to_string())
    })?;
    let target_reply_count = target
        .reply_count
        .checked_add(published_reply_count)
        .ok_or_else(|| {
            ForumError::Validation("Forum target category reply counter overflow".to_string())
        })?;

    let mut source_active: forum_category::ActiveModel = source.into();
    source_active.topic_count = Set(source_topic_count);
    source_active.reply_count = Set(source_reply_count);
    source_active.updated_at = Set(now.into());
    forum_category::Entity::update(source_active)
        .validate()?
        .filter(storage.predicate::<forum_category::Entity>())
        .exec(txn)
        .await?;

    let mut target_active: forum_category::ActiveModel = target.into();
    target_active.topic_count = Set(target_topic_count);
    target_active.reply_count = Set(target_reply_count);
    target_active.updated_at = Set(now.into());
    forum_category::Entity::update(target_active)
        .validate()?
        .filter(storage.predicate::<forum_category::Entity>())
        .exec(txn)
        .await?;
    Ok(())
}

fn topic_moved_payload(
    operation_id: Uuid,
    topic_id: Uuid,
    source_category_id: Uuid,
    target_category_id: Uuid,
    published_reply_count: i32,
    reason: &str,
) -> JsonValue {
    json!({
        "operation_id": operation_id,
        "topic_id": topic_id,
        "source_category_id": source_category_id,
        "target_category_id": target_category_id,
        "published_reply_count": published_reply_count,
        "reason": reason,
    })
}

async fn validate_existing_semantic_event_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    operation: &forum_topic_move_operation::Model,
) -> ForumResult<()> {
    let event = storage
        .rows::<forum_domain_event::Entity>()
        .filter(forum_domain_event::Column::EventId.eq(operation.event_id))
        .one(txn)
        .await?
        .ok_or_else(|| {
            ForumError::Validation(
                "Forum topic move operation is missing its semantic event".to_string(),
            )
        })?;
    let expected_payload = topic_moved_payload(
        operation.operation_id,
        operation.topic_id,
        operation.source_category_id,
        operation.target_category_id,
        operation.published_reply_count,
        &operation.reason,
    );
    if event.aggregate_type != FORUM_TOPIC_MOVED_AGGREGATE_TYPE
        || event.aggregate_id != operation.topic_id
        || event.event_type != FORUM_TOPIC_MOVED_EVENT_TYPE
        || event.schema_version != 1
        || event.actor_id != Some(operation.actor_id)
        || event.payload != expected_payload
    {
        return Err(ForumError::Validation(
            "Forum topic move operation semantic event does not match its receipt".to_string(),
        ));
    }
    Ok(())
}

fn operation_to_result(operation: forum_topic_move_operation::Model) -> ForumTopicMoveResult {
    ForumTopicMoveResult {
        operation_id: operation.operation_id,
        event_id: operation.event_id,
        topic_id: operation.topic_id,
        source_category_id: operation.source_category_id,
        target_category_id: operation.target_category_id,
        actor_id: operation.actor_id,
        reason: operation.reason,
        published_reply_count: operation.published_reply_count,
        moved_at: operation.moved_at.with_timezone(&Utc),
    }
}
