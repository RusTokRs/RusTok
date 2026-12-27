use std::collections::{HashMap, HashSet};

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
    forum_domain_event, forum_topic_merge_operation, forum_topic_merge_tag_reconciliation,
    forum_topic_tag,
};
use crate::error::{ForumError, ForumResult};
use crate::state_machine::TopicStatus;

use super::projection_invalidation::publish_forum_topic_projection_in_tx;
use super::rbac::enforce_scope;
use super::topic::lock_live_topic_rows_in_tx;
use super::topic_tag_lock::lock_topic_tag_scopes_in_tx;

pub const MAX_FORUM_TOPIC_MERGE_TAGS: u64 = 500;
pub const MAX_FORUM_TOPIC_MERGE_TAG_REASON_LEN: usize = 500;
const FORUM_TOPIC_MERGE_TAGS_RECONCILED_EVENT_TYPE: &str = "forum.topic.merge.tags_reconciled";
const FORUM_TOPIC_MERGE_TAGS_AGGREGATE_TYPE: &str = "forum_topic";
const FORUM_TOPIC_MERGED_EVENT_TYPE: &str = "forum.topic.merged";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileForumTopicMergeTagsInput {
    pub operation_id: Uuid,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForumTopicMergeTagReconciliationResult {
    pub operation_id: Uuid,
    pub event_id: Uuid,
    pub merge_operation_id: Uuid,
    pub source_topic_id: Uuid,
    pub target_topic_id: Uuid,
    pub actor_id: Uuid,
    pub reason: String,
    pub source_tag_count: i32,
    pub moved_source_only_count: i32,
    pub deduplicated_existing_count: i32,
    pub reconciled_at: DateTime<Utc>,
}

/// Reconcile topic-tag relations after one completed FORUM-21B topic merge.
///
/// Tag membership is a set keyed by taxonomy term identity. Source-only rows move to the retained
/// target without changing row identity or creation time. When the target already has the same
/// term, its row remains authoritative and only the source duplicate is deleted. The source topic
/// must already be the archived, locked tombstone recorded by the immutable merge receipt.
pub struct ForumTopicMergeTagReconciliationService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
}

impl ForumTopicMergeTagReconciliationService {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self { db, event_bus }
    }

    #[instrument(skip(self, security, input))]
    pub async fn reconcile_merge_tags(
        &self,
        storage: StorageScope,
        merge_operation_id: Uuid,
        security: SecurityContext,
        input: ReconcileForumTopicMergeTagsInput,
    ) -> ForumResult<ForumTopicMergeTagReconciliationResult> {
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;
        let actor_id = security.user_id.ok_or_else(|| {
            ForumError::Validation(
                "Forum topic merge tag reconciliation requires a human actor".to_string(),
            )
        })?;
        let reason = validate_input(merge_operation_id, actor_id, &input)?;

        let txn = begin_storage_write(&self.db).await?;
        // Match the outer merge's lock order before taking the domain recovery
        // lock. A legacy receipt may share its target with a concurrent merge.
        super::topic_merge::lock_topic_merge_tenant_in_tx(&txn, storage.for_adapter()).await?;
        let (operation, created) = self
            .reconcile_in_tx(
                &txn,
                storage,
                merge_operation_id,
                actor_id,
                input.operation_id,
                &reason,
            )
            .await?
            .ok_or_else(|| ForumError::TopicMergeTagReconciliationConflict(input.operation_id))?;
        if created {
            publish_forum_topic_projection_in_tx(
                &self.event_bus,
                &txn,
                storage,
                Some(actor_id),
                operation.source_topic_id,
            )
            .await?;
            publish_forum_topic_projection_in_tx(
                &self.event_bus,
                &txn,
                storage,
                Some(actor_id),
                operation.target_topic_id,
            )
            .await?;
        }
        txn.commit().await?;
        Ok(operation_to_result(operation))
    }

    /// Transaction-composed core of [`Self::reconcile_merge_tags`]. The Forum
    /// topic merge owner calls it inside the merge transaction so
    /// source-topic tag assignments follow the retained target atomically with every
    /// other merge effect. Returns the persisted reconciliation row, or `None` when a
    /// reconciliation for this merge operation already ran — the caller treats
    /// `None` as an idempotent no-op.
    /// The boolean distinguishes a newly persisted receipt from an exact replay.
    /// Standalone recovery publishes its own invalidations; the composing merge
    /// publishes once after all follow-ups finish.
    /// The caller must hold the tenant merge lock before acquiring any topic
    /// row or domain reconciliation lock.
    #[instrument(skip_all)]
    pub(crate) async fn reconcile_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        merge_operation_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        reason: &str,
    ) -> ForumResult<Option<(forum_topic_merge_tag_reconciliation::Model, bool)>> {
        lock_reconciliation_in_tx(txn, storage).await?;

        if let Some(existing) = storage
            .rows::<forum_topic_merge_tag_reconciliation::Entity>()
            .filter(forum_topic_merge_tag_reconciliation::Column::OperationId.eq(operation_id))
            .one(txn)
            .await?
        {
            if existing.merge_operation_id != merge_operation_id
                || existing.actor_id != actor_id
                || existing.reason != reason
            {
                return Err(ForumError::TopicMergeTagReconciliationConflict(
                    operation_id,
                ));
            }
            validate_reconciliation_event_in_tx(txn, storage, &existing).await?;
            lock_topic_tag_scopes_in_tx(
                txn,
                storage,
                &[existing.source_topic_id, existing.target_topic_id],
            )
            .await?;
            ensure_source_tags_empty_in_tx(txn, storage, existing.source_topic_id).await?;
            return Ok(Some((existing, false)));
        }

        if storage
            .rows::<forum_topic_merge_tag_reconciliation::Entity>()
            .filter(
                forum_topic_merge_tag_reconciliation::Column::MergeOperationId
                    .eq(merge_operation_id),
            )
            .one(txn)
            .await?
            .is_some()
        {
            // The reconciliation for this merge already ran (in the merge
            // transaction itself or through this owner): replaying would
            // duplicate the audit row, so the caller receives an idempotent
            // no-op instead.
            return Ok(None);
        }

        let merge = storage
            .rows::<forum_topic_merge_operation::Entity>()
            .filter(forum_topic_merge_operation::Column::OperationId.eq(merge_operation_id))
            .one(txn)
            .await?
            .ok_or_else(|| {
                ForumError::Validation(
                    "Forum topic merge tag reconciliation requires an existing merge receipt"
                        .to_string(),
                )
            })?;
        validate_merge_event_in_tx(txn, storage, &merge).await?;

        let topics = lock_live_topic_rows_in_tx(
            txn,
            storage,
            &[merge.source_topic_id, merge.target_topic_id],
        )
        .await?;
        let topics = topics
            .into_iter()
            .map(|topic| (topic.id, topic))
            .collect::<HashMap<_, _>>();
        let source = topics
            .get(&merge.source_topic_id)
            .ok_or(ForumError::TopicNotFound(merge.source_topic_id))?;
        let target = topics
            .get(&merge.target_topic_id)
            .ok_or(ForumError::TopicNotFound(merge.target_topic_id))?;
        if source.status != TopicStatus::Archived || !source.is_locked {
            return Err(ForumError::Validation(
                "Forum topic merge tag reconciliation requires the archived locked source tombstone"
                    .to_string(),
            ));
        }
        if target.status == TopicStatus::Archived {
            return Err(ForumError::Validation(
                "Forum topic merge tag reconciliation requires an active retained target"
                    .to_string(),
            ));
        }
        if target.category_id != merge.category_id {
            return Err(ForumError::Validation(
                "Forum topic merge tag reconciliation does not match the merge category"
                    .to_string(),
            ));
        }

        lock_topic_tag_scopes_in_tx(
            txn,
            storage,
            &[merge.source_topic_id, merge.target_topic_id],
        )
        .await?;

        let source_rows = storage
            .rows::<forum_topic_tag::Entity>()
            .filter(forum_topic_tag::Column::TopicId.eq(merge.source_topic_id))
            .order_by_asc(forum_topic_tag::Column::TermId)
            .order_by_asc(forum_topic_tag::Column::Id)
            .limit(MAX_FORUM_TOPIC_MERGE_TAGS + 1)
            .all(txn)
            .await?;
        if source_rows.len() as u64 > MAX_FORUM_TOPIC_MERGE_TAGS {
            return Err(ForumError::Validation(format!(
                "Forum topic merge tag source must not exceed {MAX_FORUM_TOPIC_MERGE_TAGS} rows"
            )));
        }

        let source_term_ids = source_rows
            .iter()
            .map(|row| row.term_id)
            .collect::<Vec<_>>();
        let target_rows = if source_term_ids.is_empty() {
            Vec::new()
        } else {
            storage
                .rows::<forum_topic_tag::Entity>()
                .filter(forum_topic_tag::Column::TopicId.eq(merge.target_topic_id))
                .filter(forum_topic_tag::Column::TermId.is_in(source_term_ids))
                .all(txn)
                .await?
        };
        let target_terms: HashSet<_> = target_rows.into_iter().map(|row| row.term_id).collect();
        let (overlap, source_only): (Vec<_>, Vec<_>) = source_rows
            .iter()
            .partition(|row| target_terms.contains(&row.term_id));
        let partition = storage.predicate::<forum_topic_tag::Entity>();
        let source_topic = forum_topic_tag::Column::TopicId.eq(merge.source_topic_id);
        if !overlap.is_empty() {
            let deleted = forum_topic_tag::Entity::delete_many()
                .filter(partition.clone())
                .filter(source_topic.clone())
                .filter(forum_topic_tag::Column::Id.is_in(overlap.iter().map(|row| row.id)))
                .exec(txn)
                .await?;
            ensure_tag_count(deleted.rows_affected, overlap.len())?;
        }
        if !source_only.is_empty() {
            let moved = forum_topic_tag::Entity::update_many()
                .filter(partition)
                .filter(source_topic)
                .filter(forum_topic_tag::Column::Id.is_in(source_only.iter().map(|row| row.id)))
                .set(forum_topic_tag::ActiveModel {
                    topic_id: Set(merge.target_topic_id),
                    ..Default::default()
                })
                .exec(txn)
                .await?;
            ensure_tag_count(moved.rows_affected, source_only.len())?;
        }

        ensure_source_tags_empty_in_tx(txn, storage, merge.source_topic_id).await?;
        // All three counts are at most MAX_FORUM_TOPIC_MERGE_TAGS.
        let source_tag_count = source_rows.len() as i32;
        let moved_source_only_count = source_only.len() as i32;
        let deduplicated_existing_count = overlap.len() as i32;

        let now = Utc::now();
        let payload = reconciliation_payload(
            operation_id,
            merge_operation_id,
            merge.source_topic_id,
            merge.target_topic_id,
            source_tag_count,
            moved_source_only_count,
            deduplicated_existing_count,
            reason,
        );
        crate::services::event::append_event(
            txn,
            storage,
            forum_domain_event::ActiveModel {
                sequence_no: NotSet,
                event_id: Set(operation_id),
                aggregate_type: Set(FORUM_TOPIC_MERGE_TAGS_AGGREGATE_TYPE.to_string()),
                aggregate_id: Set(merge.target_topic_id),
                event_type: Set(FORUM_TOPIC_MERGE_TAGS_RECONCILED_EVENT_TYPE.to_string()),
                schema_version: Set(1),
                actor_id: Set(Some(actor_id)),
                payload: Set(payload),
                created_at: Set(now.into()),
            },
        )
        .await?;

        let operation = forum_topic_merge_tag_reconciliation::Model {
            operation_id,
            merge_operation_id,
            source_topic_id: merge.source_topic_id,
            target_topic_id: merge.target_topic_id,
            actor_id,
            reason: reason.to_owned(),
            source_tag_count,
            moved_source_only_count,
            deduplicated_existing_count,
            event_id: operation_id,
            reconciled_at: now.into(),
        };
        storage
            .insert_on::<forum_topic_merge_tag_reconciliation::Entity>(txn, [operation.clone()])
            .await?;

        Ok(Some((operation, true)))
    }
}

fn validate_input(
    merge_operation_id: Uuid,
    actor_id: Uuid,
    input: &ReconcileForumTopicMergeTagsInput,
) -> ForumResult<String> {
    for (label, value) in [
        ("operation", input.operation_id),
        ("merge operation", merge_operation_id),
        ("actor", actor_id),
    ] {
        if value.is_nil() {
            return Err(ForumError::Validation(format!(
                "Forum topic merge tag reconciliation {label} must not be nil"
            )));
        }
    }
    let reason = input.reason.trim();
    if reason.is_empty() {
        return Err(ForumError::Validation(
            "Forum topic merge tag reconciliation reason must not be empty".to_string(),
        ));
    }
    if reason.chars().count() > MAX_FORUM_TOPIC_MERGE_TAG_REASON_LEN {
        return Err(ForumError::Validation(format!(
            "Forum topic merge tag reconciliation reason must not exceed {MAX_FORUM_TOPIC_MERGE_TAG_REASON_LEN} characters"
        )));
    }
    if reason.chars().any(char::is_control) {
        return Err(ForumError::Validation(
            "Forum topic merge tag reconciliation reason must not contain control characters"
                .to_string(),
        ));
    }
    Ok(reason.to_string())
}

async fn lock_reconciliation_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
) -> ForumResult<()> {
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            txn.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 27))",
                vec![
                    format!(
                        "forum-topic-merge-tag-reconciliation:{}",
                        storage.for_adapter()
                    )
                    .into(),
                ],
            ))
            .await?;
        }
        DatabaseBackend::Sqlite => {
            txn.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                format!(
                    r#"
                INSERT INTO forum_topic_merge_tag_reconciliation_locks (
                    {PARTITION}, touched_at
                ) VALUES (?, CURRENT_TIMESTAMP)
                ON CONFLICT({PARTITION}) DO UPDATE SET touched_at = CURRENT_TIMESTAMP
                "#
                ),
                vec![storage.for_adapter().into()],
            ))
            .await?;
        }
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic merge tag reconciliation does not support database backend {backend:?}"
            )));
        }
    }
    Ok(())
}

fn ensure_tag_count(affected: u64, expected: usize) -> ForumResult<()> {
    if affected != expected as u64 {
        return Err(ForumError::Validation(
            "Forum source topic tags changed concurrently".to_string(),
        ));
    }
    Ok(())
}

async fn ensure_source_tags_empty_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    source_topic_id: Uuid,
) -> ForumResult<()> {
    let remaining = storage
        .rows::<forum_topic_tag::Entity>()
        .filter(forum_topic_tag::Column::TopicId.eq(source_topic_id))
        .count(txn)
        .await?;
    if remaining != 0 {
        return Err(ForumError::Validation(
            "Forum source topic tags remain after reconciliation".to_string(),
        ));
    }
    Ok(())
}

fn reconciliation_payload(
    operation_id: Uuid,
    merge_operation_id: Uuid,
    source_topic_id: Uuid,
    target_topic_id: Uuid,
    source_tag_count: i32,
    moved_source_only_count: i32,
    deduplicated_existing_count: i32,
    reason: &str,
) -> JsonValue {
    json!({
        "operation_id": operation_id,
        "merge_operation_id": merge_operation_id,
        "source_topic_id": source_topic_id,
        "target_topic_id": target_topic_id,
        "source_tag_count": source_tag_count,
        "moved_source_only_count": moved_source_only_count,
        "deduplicated_existing_count": deduplicated_existing_count,
        "reason": reason,
    })
}

async fn validate_merge_event_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    merge: &forum_topic_merge_operation::Model,
) -> ForumResult<()> {
    let event = storage
        .rows::<forum_domain_event::Entity>()
        .filter(forum_domain_event::Column::EventId.eq(merge.event_id))
        .one(txn)
        .await?
        .ok_or_else(|| {
            ForumError::Validation(
                "Forum topic merge receipt is missing its semantic event".to_string(),
            )
        })?;
    let expected_payload = json!({
        "operation_id": merge.operation_id,
        "source_topic_id": merge.source_topic_id,
        "target_topic_id": merge.target_topic_id,
        "category_id": merge.category_id,
        "moved_reply_count": merge.moved_reply_count,
        "moved_published_reply_count": merge.moved_published_reply_count,
        "resulting_published_reply_count": merge.resulting_published_reply_count,
        "position_offset": merge.position_offset,
        "reason": merge.reason,
    });
    if event.aggregate_type != FORUM_TOPIC_MERGE_TAGS_AGGREGATE_TYPE
        || event.aggregate_id != merge.target_topic_id
        || event.event_type != FORUM_TOPIC_MERGED_EVENT_TYPE
        || event.schema_version != 1
        || event.actor_id != Some(merge.actor_id)
        || event.payload != expected_payload
    {
        return Err(ForumError::Validation(
            "Forum topic merge receipt semantic event does not match".to_string(),
        ));
    }
    Ok(())
}

async fn validate_reconciliation_event_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    operation: &forum_topic_merge_tag_reconciliation::Model,
) -> ForumResult<()> {
    let event = storage
        .rows::<forum_domain_event::Entity>()
        .filter(forum_domain_event::Column::EventId.eq(operation.event_id))
        .one(txn)
        .await?
        .ok_or_else(|| {
            ForumError::Validation(
                "Forum topic merge tag reconciliation is missing its semantic event".to_string(),
            )
        })?;
    let expected_payload = reconciliation_payload(
        operation.operation_id,
        operation.merge_operation_id,
        operation.source_topic_id,
        operation.target_topic_id,
        operation.source_tag_count,
        operation.moved_source_only_count,
        operation.deduplicated_existing_count,
        &operation.reason,
    );
    if event.aggregate_type != FORUM_TOPIC_MERGE_TAGS_AGGREGATE_TYPE
        || event.aggregate_id != operation.target_topic_id
        || event.event_type != FORUM_TOPIC_MERGE_TAGS_RECONCILED_EVENT_TYPE
        || event.schema_version != 1
        || event.actor_id != Some(operation.actor_id)
        || event.payload != expected_payload
    {
        return Err(ForumError::Validation(
            "Forum topic merge tag reconciliation semantic event does not match its receipt"
                .to_string(),
        ));
    }
    Ok(())
}

fn operation_to_result(
    operation: forum_topic_merge_tag_reconciliation::Model,
) -> ForumTopicMergeTagReconciliationResult {
    ForumTopicMergeTagReconciliationResult {
        operation_id: operation.operation_id,
        event_id: operation.event_id,
        merge_operation_id: operation.merge_operation_id,
        source_topic_id: operation.source_topic_id,
        target_topic_id: operation.target_topic_id,
        actor_id: operation.actor_id,
        reason: operation.reason,
        source_tag_count: operation.source_tag_count,
        moved_source_only_count: operation.moved_source_only_count,
        deduplicated_existing_count: operation.deduplicated_existing_count,
        reconciled_at: operation.reconciled_at.with_timezone(&Utc),
    }
}
