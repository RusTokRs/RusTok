use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveValue::{NotSet, Set},
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction,
    EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, Statement,
    prelude::DateTimeWithTimeZone,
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
    forum_topic_merge_operation, forum_topic_merge_solution_resolution,
};
use crate::error::{ForumError, ForumResult};
use crate::state_machine::{ReplyStatus, TopicStatus};

use super::category_audience::lock_category_tree_in_tx;
use super::category_lifecycle::ensure_category_tree_target_is_active_in_tx;
use super::category_owner::CategoryService;
use super::counter_lock::lock_counter_scopes_in_tx;
use super::projection_invalidation::{
    publish_forum_category_projection_in_tx, publish_forum_topic_projection_in_tx,
};
use super::rbac::enforce_scope;
use super::reply_move_position::{
    ensure_moved_reply_position_has_successor, next_moved_reply_position_in_tx,
};
use super::topic_audience::load_policy_for_topic_with_port;
use super::topic_canonical_resolution::ensure_merge_redirect_capacity_in;
use super::topic_merge_follow_up_reconciliation::reconcile_topic_merge_follow_up_relations_in_tx;
use super::topic_route::ForumTopicRouteService;
use super::topic_split::lock_source_topic_in_tx;
use super::user_stats::UserStatsService;

pub const MAX_FORUM_TOPIC_MERGE_REASON_LEN: usize = 500;
pub const MAX_FORUM_TOPIC_MERGE_REPLIES: u64 = 500;
const FORUM_TOPIC_MERGED_EVENT_TYPE: &str = "forum.topic.merged";
const FORUM_TOPIC_MERGED_AGGREGATE_TYPE: &str = "forum_topic";
const FORUM_TOPIC_MERGED_SCHEMA_VERSION: i16 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeForumTopicInput {
    pub operation_id: Uuid,
    pub source_topic_id: Uuid,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForumTopicMergeResult {
    pub operation_id: Uuid,
    pub event_id: Uuid,
    pub source_topic_id: Uuid,
    pub target_topic_id: Uuid,
    pub category_id: Uuid,
    pub actor_id: Uuid,
    pub reason: String,
    pub moved_reply_count: i32,
    pub moved_published_reply_count: i32,
    pub resulting_published_reply_count: i32,
    pub position_offset: i64,
    pub merged_at: DateTime<Utc>,
}

#[derive(Clone)]
struct ForumTopicMergeSolutionCandidate {
    reply_id: Uuid,
    reply_author_id: Option<Uuid>,
    marked_by_user_id: Option<Uuid>,
    marked_at: DateTimeWithTimeZone,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ForumTopicMergeSolutionResolutionAudit {
    source_solution_reply_id: Uuid,
    target_solution_reply_id: Uuid,
    selected_solution_reply_id: Uuid,
    rejected_solution_reply_id: Uuid,
    rejected_solution_author_id: Option<Uuid>,
}

struct ForumTopicMergeSolutionPlan {
    source_solution_transfer: Option<ForumTopicMergeSolutionCandidate>,
    delete_source_solution: bool,
    delete_target_solution: bool,
    losing_solution_author_id: Option<Uuid>,
    audit: Option<ForumTopicMergeSolutionResolutionAudit>,
}

/// Idempotent merge of one active source topic into one retained active target topic.
///
/// Source and target may belong to the same active category or to two different active
/// categories. The target identity and topic-owned policy remain authoritative. Reply identities
/// and all reply-owned relations are retained while reply positions are shifted after the
/// target's current maximum. For a cross-category merge, the archived source tombstone stays in
/// its original category, its public category topic contribution is released, and the source
/// published-reply contribution moves to the target category with checked arithmetic. A
/// source-only accepted solution follows its unchanged reply identity and preserves its marker
/// metadata. Competing accepted solutions require the explicit manager command, which selects one
/// reply, stores both candidates in an append-only audit row linked to the immutable merge receipt,
/// and decrements the losing reply author's solution statistic exactly once. Subscriptions, tags
/// and topic-level audience relations are reconciled by their dedicated bounded policies against
/// the unchanged schema-version-1 merge event.
pub struct ForumTopicMergeService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    storage: StorageScope,
}

impl ForumTopicMergeService {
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
    pub async fn merge_topic(
        &self,
        target_topic_id: Uuid,
        security: SecurityContext,
        input: MergeForumTopicInput,
    ) -> ForumResult<ForumTopicMergeResult> {
        self.merge_topic_internal(target_topic_id, security, None, input)
            .await
    }

    #[instrument(skip(self, security, input))]
    pub async fn merge_topic_resolving_solution(
        &self,
        target_topic_id: Uuid,
        security: SecurityContext,
        selected_solution_reply_id: Uuid,
        input: MergeForumTopicInput,
    ) -> ForumResult<ForumTopicMergeResult> {
        if selected_solution_reply_id.is_nil() {
            return Err(ForumError::Validation(
                "Forum topic merge selected solution reply must not be nil".to_string(),
            ));
        }
        self.merge_topic_internal(
            target_topic_id,
            security,
            Some(selected_solution_reply_id),
            input,
        )
        .await
    }

    async fn merge_topic_internal(
        &self,
        target_topic_id: Uuid,
        security: SecurityContext,
        selected_solution_reply_id: Option<Uuid>,
        input: MergeForumTopicInput,
    ) -> ForumResult<ForumTopicMergeResult> {
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;
        let storage = self.storage;
        let actor_id = security.user_id.ok_or_else(|| {
            ForumError::Validation("Forum topic merge requires a human actor".to_string())
        })?;
        let reason = validate_merge_input(target_topic_id, actor_id, &input)?;

        let txn = begin_storage_write(&self.db).await?;
        lock_topic_merge_in_tx(&txn, storage).await?;

        if let Some(existing) = storage
            .rows::<forum_topic_merge_operation::Entity>()
            .filter(forum_topic_merge_operation::Column::OperationId.eq(input.operation_id))
            .one(&txn)
            .await?
        {
            if existing.source_topic_id != input.source_topic_id
                || existing.target_topic_id != target_topic_id
                || existing.actor_id != actor_id
                || existing.reason != reason
            {
                return Err(ForumError::TopicMergeOperationConflict(input.operation_id));
            }
            validate_existing_semantic_event_in_tx(&txn, storage, &existing).await?;
            let stored_resolution =
                load_solution_resolution_audit_in_tx(&txn, storage, existing.operation_id).await?;
            if stored_resolution
                .as_ref()
                .map(|audit| audit.selected_solution_reply_id)
                != selected_solution_reply_id
            {
                return Err(ForumError::TopicMergeOperationConflict(input.operation_id));
            }
            txn.commit().await?;
            return Ok(operation_to_result(existing));
        }

        // Match delete/restore: lock the hierarchy before any topic/counter row.
        // Exact receipt replay above intentionally does not consult current policy.
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        let preliminary_source = find_topic_in_tx(&txn, storage, input.source_topic_id).await?;
        let preliminary_target = find_topic_in_tx(&txn, storage, target_topic_id).await?;
        lock_counter_scopes_in_tx(
            &txn,
            storage.for_adapter(),
            &[
                preliminary_source.category_id,
                preliminary_target.category_id,
            ],
            &[input.source_topic_id, target_topic_id],
        )
        .await?;
        lock_topics_in_tx(&txn, storage, input.source_topic_id, target_topic_id).await?;

        let source = find_topic_in_tx(&txn, storage, input.source_topic_id).await?;
        let target = find_topic_in_tx(&txn, storage, target_topic_id).await?;
        if source.category_id != preliminary_source.category_id
            || target.category_id != preliminary_target.category_id
        {
            return Err(ForumError::Validation(
                "Forum topic merge category changed concurrently".to_string(),
            ));
        }
        if source.status == TopicStatus::Archived || target.status == TopicStatus::Archived {
            return Err(ForumError::Validation(
                "Forum topic merge requires active source and target topics".to_string(),
            ));
        }
        source.status.validate_transition(&TopicStatus::Archived)?;
        ensure_merge_redirect_capacity_in(&txn, storage, source.id, target.id).await?;
        let source_category_id = source.category_id;
        let target_category_id = target.category_id;
        let source_author_id = source.author_id;
        ensure_categories_active_in_tx(
            self.taxonomy_port.as_ref(),
            &txn,
            storage,
            &[source_category_id, target_category_id],
        )
        .await?;

        let solution_topics = vec![source.id, target.id];
        super::topic_solution_lock::lock_solution_keys_in_tx(&txn, storage, solution_topics)
            .await?;
        let source_solution = load_valid_solution_in_tx(&txn, storage, source.id, "source").await?;
        let target_solution = load_valid_solution_in_tx(&txn, storage, target.id, "target").await?;
        let solution_plan = plan_solution_merge(
            input.operation_id,
            selected_solution_reply_id,
            source_solution.as_ref(),
            target_solution.as_ref(),
        )?;

        // A whole merge relocates every source reply. Delete snapshots and
        // tombstones are immutable; do not bypass the database guard or
        // silently leave part of the source thread behind.
        if storage
            .rows::<forum_reply::Entity>()
            .filter(forum_reply::Column::TopicId.eq(source.id))
            .filter(forum_reply::Column::Status.eq(ReplyStatus::Deleted))
            .count(&txn)
            .await?
            > 0
        {
            return Err(ForumError::ReplyDeleted);
        }
        let source_reply_count = storage
            .rows::<forum_reply::Entity>()
            .filter(forum_reply::Column::TopicId.eq(source.id))
            .count(&txn)
            .await?;
        if source_reply_count > MAX_FORUM_TOPIC_MERGE_REPLIES {
            return Err(ForumError::Validation(format!(
                "Forum topic merge source must not exceed {MAX_FORUM_TOPIC_MERGE_REPLIES} replies"
            )));
        }
        let moved_reply_count = i32::try_from(source_reply_count).map_err(|_| {
            ForumError::Validation("Forum topic merge reply count exceeds supported range".into())
        })?;
        let moved_published_reply_count =
            approved_reply_count_in_tx(&txn, storage, source.id).await?;
        if moved_published_reply_count != source.reply_count {
            return Err(ForumError::Validation(
                "Forum source topic published reply counter is inconsistent".to_string(),
            ));
        }
        let target_published_reply_count =
            approved_reply_count_in_tx(&txn, storage, target.id).await?;
        if target_published_reply_count != target.reply_count {
            return Err(ForumError::Validation(
                "Forum target topic published reply counter is inconsistent".to_string(),
            ));
        }
        let resulting_published_reply_count = target_published_reply_count
            .checked_add(moved_published_reply_count)
            .ok_or_else(|| {
                ForumError::Validation(
                    "Forum target topic published reply counter overflow".to_string(),
                )
            })?;

        let position_offset = next_moved_reply_position_in_tx(&txn, storage, target.id).await? - 1;
        let source_max_position = max_reply_position_in_tx(&txn, storage, source.id).await?;
        let last_moved_position = position_offset
            .checked_add(source_max_position)
            .ok_or_else(|| {
                ForumError::Validation("Forum merged reply position overflow".to_string())
            })?;
        if source_reply_count > 0 {
            ensure_moved_reply_position_has_successor(last_moved_position)?;
        }

        if solution_plan.delete_source_solution {
            delete_solution_in_tx(&txn, storage, source.id, "source").await?;
        }
        if solution_plan.delete_target_solution {
            delete_solution_in_tx(&txn, storage, target.id, "target").await?;
        }

        move_replies_in_tx(
            &txn,
            storage,
            source.id,
            target.id,
            position_offset,
            source_reply_count,
        )
        .await?;
        if let Some(solution) = solution_plan.source_solution_transfer.as_ref() {
            insert_transferred_solution_in_tx(&txn, storage, target.id, solution).await?;
            let transferred =
                load_valid_solution_in_tx(&txn, storage, target.id, "transferred target")
                    .await?
                    .ok_or_else(|| {
                        ForumError::Validation(
                            "Forum transferred accepted solution is missing".to_string(),
                        )
                    })?;
            if transferred.reply_id != solution.reply_id
                || transferred.marked_by_user_id != solution.marked_by_user_id
                || transferred.marked_at != solution.marked_at
            {
                return Err(ForumError::Validation(
                    "Forum transferred accepted solution metadata changed".to_string(),
                ));
            }
        }

        // The user-statistics guard recomputes every counter from the current
        // owner rows on a write. Both accepted relations may belong to the same
        // author; do not reconcile while the winning relation is temporarily
        // absent. Keep this before archiving the source, so a shared topic
        // author is not reconciled ahead of the subsequent topic-count delta.
        if solution_plan.audit.is_some() {
            UserStatsService::adjust_solution_count_in_tx(
                &txn,
                storage.for_adapter(),
                solution_plan.losing_solution_author_id,
                -1,
            )
            .await?;
        }

        let now = Utc::now();
        // `last_reply_at` is the derived recency projection of the newest
        // approved reply (see `TopicService::adjust_reply_count_in_tx`). Merge
        // rewrites the counter directly, so it must recompute the projection
        // after the reply rows moved: otherwise the target keeps a stale
        // recency until its next reply and the fixed recent-activity order (and
        // its keyset cursor) disagree with the counter the merge just wrote.
        let target_last_reply_at = storage
            .rows::<forum_reply::Entity>()
            .filter(forum_reply::Column::TopicId.eq(target.id))
            .filter(forum_reply::Column::Status.eq(ReplyStatus::Approved))
            .order_by_desc(forum_reply::Column::CreatedAt)
            .one(&txn)
            .await?
            .map(|reply| reply.created_at);
        let mut target_active: forum_topic::ActiveModel = target.into();
        target_active.reply_count = Set(resulting_published_reply_count);
        target_active.last_reply_at = Set(target_last_reply_at);
        target_active.updated_at = Set(now.into());
        forum_topic::Entity::update(target_active)
            .validate()?
            .filter(storage.predicate::<forum_topic::Entity>())
            .exec_without_returning(&txn)
            .await?;
        let target = find_topic_in_tx(&txn, storage, target_topic_id).await?;
        load_policy_for_topic_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage.for_adapter(),
            &target,
        )
        .await?;

        let mut source_active: forum_topic::ActiveModel = source.into();
        source_active.status = Set(TopicStatus::Archived);
        source_active.is_locked = Set(true);
        source_active.reply_count = Set(0);
        source_active.last_reply_at = Set(None);
        source_active.updated_at = Set(now.into());
        forum_topic::Entity::update(source_active)
            .validate()?
            .filter(storage.predicate::<forum_topic::Entity>())
            .exec_without_returning(&txn)
            .await?;

        // Counter invariant: an archived topic no longer contributes to the
        // public category aggregate or to its author's topic total (deleted
        // topics follow the same rule via the delete owner). The source was
        // counted from creation, so archiving it as the merge tombstone must
        // release that contribution.
        if source_category_id == target_category_id {
            CategoryService::adjust_counters_in_tx(
                &txn,
                storage.for_adapter(),
                source_category_id,
                -1,
                0,
            )
            .await?;
        } else {
            // A category counter write recomputes both counts from owner rows.
            // Preserve the old reply count until both source deltas have been
            // validated, then write them together.
            transfer_cross_category_reply_counters_in_tx(
                &txn,
                storage,
                source_category_id,
                target_category_id,
                moved_published_reply_count,
            )
            .await?;
        }
        UserStatsService::adjust_topic_count_in_tx(
            &txn,
            storage.for_adapter(),
            source_author_id,
            -1,
        )
        .await?;

        ForumTopicRouteService::record_merge_redirect_aliases_in_tx(
            &txn,
            storage,
            input.source_topic_id,
            target_topic_id,
            &reason,
        )
        .await?;

        let payload = topic_merged_payload(
            input.operation_id,
            input.source_topic_id,
            target_topic_id,
            target.category_id,
            moved_reply_count,
            moved_published_reply_count,
            resulting_published_reply_count,
            position_offset,
            &reason,
        );
        crate::services::event::append_event(
            &txn,
            storage,
            forum_domain_event::ActiveModel {
                sequence_no: NotSet,
                event_id: Set(input.operation_id),
                aggregate_type: Set(FORUM_TOPIC_MERGED_AGGREGATE_TYPE.to_string()),
                aggregate_id: Set(target_topic_id),
                event_type: Set(FORUM_TOPIC_MERGED_EVENT_TYPE.to_string()),
                schema_version: Set(FORUM_TOPIC_MERGED_SCHEMA_VERSION),
                actor_id: Set(Some(actor_id)),
                payload: Set(payload),
                created_at: Set(now.into()),
            },
        )
        .await?;

        let operation = storage
            .insert_legacy_on::<forum_topic_merge_operation::Entity>(
                &txn,
                forum_topic_merge_operation::ActiveModel {
                    operation_id: Set(input.operation_id),
                    source_topic_id: Set(input.source_topic_id),
                    target_topic_id: Set(target_topic_id),
                    category_id: Set(target.category_id),
                    actor_id: Set(actor_id),
                    reason: Set(reason.clone()),
                    moved_reply_count: Set(moved_reply_count),
                    moved_published_reply_count: Set(moved_published_reply_count),
                    resulting_published_reply_count: Set(resulting_published_reply_count),
                    position_offset: Set(position_offset),
                    event_id: Set(input.operation_id),
                    merged_at: Set(now.into()),
                    ..Default::default()
                },
            )
            .await?;

        if let Some(audit) = solution_plan.audit.as_ref() {
            storage
                .insert_on::<forum_topic_merge_solution_resolution::Entity>(
                    &txn,
                    [forum_topic_merge_solution_resolution::Model {
                        operation_id: input.operation_id,
                        source_solution_reply_id: audit.source_solution_reply_id,
                        target_solution_reply_id: audit.target_solution_reply_id,
                        selected_solution_reply_id: audit.selected_solution_reply_id,
                        rejected_solution_reply_id: audit.rejected_solution_reply_id,
                        rejected_solution_author_id: audit.rejected_solution_author_id,
                        resolved_at: now.into(),
                    }],
                )
                .await?;
        }

        // Reconcile per-user and per-topic relations that would otherwise stay
        // stranded on the archived merge tombstone: subscriptions, read
        // states, votes, tags and the richer audience membership rows of the
        // source topic follow its replies into the retained target inside the
        // same transaction. Each reconciliation owner is idempotent and keyed
        // by a deterministic derivation of this merge operation id, so an
        // exact retry of the operator request replays them harmlessly.
        reconcile_topic_merge_follow_up_relations_in_tx(
            &self.db,
            &self.event_bus,
            &txn,
            storage,
            input.operation_id,
            actor_id,
        )
        .await?;

        // Publish once, after every composed relation has reached its final state.
        publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            storage,
            Some(actor_id),
            input.source_topic_id,
        )
        .await?;
        publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            storage,
            Some(actor_id),
            target_topic_id,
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
        if target_category_id != source_category_id {
            publish_forum_category_projection_in_tx(
                &self.event_bus,
                &txn,
                storage,
                Some(actor_id),
                target_category_id,
            )
            .await?;
        }

        txn.commit().await?;
        Ok(operation_to_result(operation))
    }
}

fn validate_merge_input(
    target_topic_id: Uuid,
    actor_id: Uuid,
    input: &MergeForumTopicInput,
) -> ForumResult<String> {
    for (label, value) in [
        ("operation", input.operation_id),
        ("source topic", input.source_topic_id),
        ("target topic", target_topic_id),
        ("actor", actor_id),
    ] {
        if value.is_nil() {
            return Err(ForumError::Validation(format!(
                "Forum topic merge {label} must not be nil"
            )));
        }
    }
    if input.source_topic_id == target_topic_id {
        return Err(ForumError::Validation(
            "Forum topic merge source and target must differ".to_string(),
        ));
    }
    let reason = input.reason.trim();
    if reason.is_empty() {
        return Err(ForumError::Validation(
            "Forum topic merge reason must not be empty".to_string(),
        ));
    }
    if reason.chars().count() > MAX_FORUM_TOPIC_MERGE_REASON_LEN {
        return Err(ForumError::Validation(format!(
            "Forum topic merge reason must not exceed {MAX_FORUM_TOPIC_MERGE_REASON_LEN} characters"
        )));
    }
    if reason.chars().any(char::is_control) {
        return Err(ForumError::Validation(
            "Forum topic merge reason must not contain control characters".to_string(),
        ));
    }
    Ok(reason.to_string())
}

fn plan_solution_merge(
    operation_id: Uuid,
    selected_solution_reply_id: Option<Uuid>,
    source_solution: Option<&ForumTopicMergeSolutionCandidate>,
    target_solution: Option<&ForumTopicMergeSolutionCandidate>,
) -> ForumResult<ForumTopicMergeSolutionPlan> {
    match (source_solution, target_solution, selected_solution_reply_id) {
        (None, None, None) | (None, Some(_), None) => Ok(ForumTopicMergeSolutionPlan {
            source_solution_transfer: None,
            delete_source_solution: false,
            delete_target_solution: false,
            losing_solution_author_id: None,
            audit: None,
        }),
        (Some(source), None, None) => Ok(ForumTopicMergeSolutionPlan {
            source_solution_transfer: Some(source.clone()),
            delete_source_solution: true,
            delete_target_solution: false,
            losing_solution_author_id: None,
            audit: None,
        }),
        (Some(_), Some(_), None) => Err(ForumError::TopicMergeSolutionConflict(operation_id)),
        (Some(source), Some(target), Some(selected)) => {
            let (
                source_solution_transfer,
                delete_target_solution,
                losing_solution_author_id,
                rejected_solution_reply_id,
                rejected_solution_author_id,
            ) = if selected == source.reply_id {
                (
                    Some(source.clone()),
                    true,
                    target.reply_author_id,
                    target.reply_id,
                    target.reply_author_id,
                )
            } else if selected == target.reply_id {
                (
                    None,
                    false,
                    source.reply_author_id,
                    source.reply_id,
                    source.reply_author_id,
                )
            } else {
                return Err(ForumError::Validation(
                    "Forum topic merge selected solution must identify one competing accepted reply"
                        .to_string(),
                ));
            };
            Ok(ForumTopicMergeSolutionPlan {
                source_solution_transfer,
                delete_source_solution: true,
                delete_target_solution,
                losing_solution_author_id,
                audit: Some(ForumTopicMergeSolutionResolutionAudit {
                    source_solution_reply_id: source.reply_id,
                    target_solution_reply_id: target.reply_id,
                    selected_solution_reply_id: selected,
                    rejected_solution_reply_id,
                    rejected_solution_author_id,
                }),
            })
        }
        (_, _, Some(_)) => Err(ForumError::Validation(
            "Forum topic merge solution selection requires competing accepted solutions"
                .to_string(),
        )),
    }
}

pub(super) async fn lock_topic_merge_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
) -> ForumResult<()> {
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            // Serialize merge receipt creation and standalone follow-up recovery.
            // The hierarchy scope is acquired separately before mutable topic work.
            txn.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 21))",
                vec![format!("forum-topic-merge:{}", storage.for_adapter()).into()],
            ))
            .await?;
        }
        DatabaseBackend::Sqlite => {
            txn.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                format!(
                    r#"
                INSERT INTO forum_topic_merge_locks ({PARTITION}, touched_at)
                VALUES (?, CURRENT_TIMESTAMP)
                ON CONFLICT({PARTITION}) DO UPDATE SET touched_at = CURRENT_TIMESTAMP
                "#
                ),
                vec![storage.for_adapter().into()],
            ))
            .await?;
        }
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic merge does not support database backend {backend:?}"
            )));
        }
    }
    Ok(())
}

async fn lock_topics_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    source_topic_id: Uuid,
    target_topic_id: Uuid,
) -> ForumResult<()> {
    let mut ids = [source_topic_id, target_topic_id];
    ids.sort_unstable();
    for topic_id in ids {
        lock_source_topic_in_tx(txn, storage, topic_id).await?;
    }
    Ok(())
}

async fn find_topic_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
) -> ForumResult<forum_topic::Model> {
    super::topic::live_topic_rows(storage)
        .filter(forum_topic::Column::Id.eq(topic_id))
        .one(txn)
        .await?
        .ok_or(ForumError::TopicNotFound(topic_id))
}

async fn ensure_categories_active_in_tx(
    port: &dyn crate::ForumTaxonomyPort,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    category_ids: &[Uuid],
) -> ForumResult<()> {
    let mut ids = category_ids.to_vec();
    ids.sort();
    ids.dedup();
    for category_id in ids {
        ensure_category_active_in_tx(port, txn, storage, category_id).await?;
    }
    Ok(())
}

async fn ensure_category_active_in_tx(
    port: &dyn crate::ForumTaxonomyPort,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<()> {
    ensure_category_tree_target_is_active_in_tx(port, txn, storage.for_adapter(), category_id).await
}

async fn transfer_cross_category_reply_counters_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    source_category_id: Uuid,
    target_category_id: Uuid,
    moved_published_reply_count: i32,
) -> ForumResult<()> {
    if source_category_id == target_category_id {
        return Ok(());
    }
    if moved_published_reply_count < 0 {
        return Err(ForumError::Validation(
            "Forum cross-category merge published reply count must not be negative".to_string(),
        ));
    }

    let source = storage
        .rows::<forum_category::Entity>()
        .filter(forum_category::Column::Id.eq(source_category_id))
        .one(txn)
        .await?
        .ok_or(ForumError::CategoryNotFound(source_category_id))?;
    let target = storage
        .rows::<forum_category::Entity>()
        .filter(forum_category::Column::Id.eq(target_category_id))
        .one(txn)
        .await?
        .ok_or(ForumError::CategoryNotFound(target_category_id))?;

    if source.topic_count <= 0 || target.topic_count <= 0 {
        return Err(ForumError::Validation(
            "Forum cross-category merge category topic counters are inconsistent".to_string(),
        ));
    }
    if source.reply_count < moved_published_reply_count {
        return Err(ForumError::Validation(
            "Forum source category published reply counter is inconsistent".to_string(),
        ));
    }
    if target.reply_count < 0 {
        return Err(ForumError::Validation(
            "Forum target category published reply counter is inconsistent".to_string(),
        ));
    }

    let source_topic_count = source.topic_count.checked_sub(1).ok_or_else(|| {
        ForumError::Validation("Forum source category topic counter underflow".to_string())
    })?;
    let source_reply_count = source
        .reply_count
        .checked_sub(moved_published_reply_count)
        .ok_or_else(|| {
            ForumError::Validation(
                "Forum source category published reply counter is inconsistent".to_string(),
            )
        })?;
    let target_reply_count = target
        .reply_count
        .checked_add(moved_published_reply_count)
        .ok_or_else(|| {
            ForumError::Validation(
                "Forum target category published reply counter overflow".to_string(),
            )
        })?;
    let now = Utc::now();

    let mut source_active: forum_category::ActiveModel = source.into();
    source_active.topic_count = Set(source_topic_count);
    source_active.reply_count = Set(source_reply_count);
    source_active.updated_at = Set(now.into());
    forum_category::Entity::update(source_active)
        .validate()?
        .filter(storage.predicate::<forum_category::Entity>())
        .exec_without_returning(txn)
        .await?;

    let mut target_active: forum_category::ActiveModel = target.into();
    target_active.reply_count = Set(target_reply_count);
    target_active.updated_at = Set(now.into());
    forum_category::Entity::update(target_active)
        .validate()?
        .filter(storage.predicate::<forum_category::Entity>())
        .exec_without_returning(txn)
        .await?;
    Ok(())
}

async fn load_valid_solution_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
    label: &str,
) -> ForumResult<Option<ForumTopicMergeSolutionCandidate>> {
    let solution = storage
        .rows::<forum_solution::Entity>()
        .filter(forum_solution::Column::TopicId.eq(topic_id))
        .one(txn)
        .await?;
    let Some(solution) = solution else {
        return Ok(None);
    };
    let reply = storage
        .rows::<forum_reply::Entity>()
        .filter(forum_reply::Column::Id.eq(solution.reply_id))
        .filter(forum_reply::Column::TopicId.eq(topic_id))
        .filter(forum_reply::Column::Status.eq(ReplyStatus::Approved))
        .one(txn)
        .await?;
    let Some(reply) = reply else {
        return Err(ForumError::Validation(format!(
            "Forum topic merge requires a valid approved non-deleted {label} solution"
        )));
    };
    Ok(Some(ForumTopicMergeSolutionCandidate {
        reply_id: solution.reply_id,
        reply_author_id: reply.author_id,
        marked_by_user_id: solution.marked_by_user_id,
        marked_at: solution.marked_at,
    }))
}

async fn delete_solution_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
    label: &str,
) -> ForumResult<()> {
    let result = forum_solution::Entity::delete_many()
        .filter(storage.predicate::<forum_solution::Entity>())
        .filter(forum_solution::Column::TopicId.eq(topic_id))
        .exec(txn)
        .await?;
    if result.rows_affected != 1 {
        return Err(ForumError::Validation(format!(
            "Forum {label} accepted solution changed concurrently"
        )));
    }
    Ok(())
}

async fn insert_transferred_solution_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    target_topic_id: Uuid,
    solution: &ForumTopicMergeSolutionCandidate,
) -> ForumResult<()> {
    storage
        .insert_on::<forum_solution::Entity>(
            txn,
            [forum_solution::Model {
                topic_id: target_topic_id,
                reply_id: solution.reply_id,
                marked_by_user_id: solution.marked_by_user_id,
                marked_at: solution.marked_at,
            }],
        )
        .await?;
    Ok(())
}

async fn approved_reply_count_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
) -> ForumResult<i32> {
    let count = storage
        .rows::<forum_reply::Entity>()
        .filter(forum_reply::Column::TopicId.eq(topic_id))
        .filter(forum_reply::Column::Status.eq(ReplyStatus::Approved))
        .count(txn)
        .await?;
    i32::try_from(count).map_err(|_| {
        ForumError::Validation("Forum published reply count exceeds supported range".to_string())
    })
}

async fn max_reply_position_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
) -> ForumResult<i64> {
    Ok(storage
        .rows::<forum_reply::Entity>()
        .filter(forum_reply::Column::TopicId.eq(topic_id))
        .order_by_desc(forum_reply::Column::Position)
        .one(txn)
        .await?
        .map_or(0, |reply| reply.position))
}

async fn move_replies_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    source_topic_id: Uuid,
    target_topic_id: Uuid,
    position_offset: i64,
    expected_rows: u64,
) -> ForumResult<()> {
    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!(
                r#"
            UPDATE forum_replies
               SET topic_id = $1,
                   position = position + $2,
                   updated_at = CURRENT_TIMESTAMP
             WHERE {PARTITION} = $3
               AND topic_id = $4
            "#
            ),
            vec![
                target_topic_id.into(),
                position_offset.into(),
                storage.for_adapter().into(),
                source_topic_id.into(),
            ],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            format!(
                r#"
            UPDATE forum_replies
               SET topic_id = ?,
                   position = position + ?,
                   updated_at = CURRENT_TIMESTAMP
             WHERE {PARTITION} = ?
               AND topic_id = ?
            "#
            ),
            vec![
                target_topic_id.into(),
                position_offset.into(),
                storage.for_adapter().into(),
                source_topic_id.into(),
            ],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic merge does not support database backend {backend:?}"
            )));
        }
    };
    let result = txn.execute_raw(statement).await?;
    if result.rows_affected() != expected_rows {
        return Err(ForumError::Validation(
            "Forum topic merge reply set changed concurrently".to_string(),
        ));
    }
    Ok(())
}

fn topic_merged_payload(
    operation_id: Uuid,
    source_topic_id: Uuid,
    target_topic_id: Uuid,
    category_id: Uuid,
    moved_reply_count: i32,
    moved_published_reply_count: i32,
    resulting_published_reply_count: i32,
    position_offset: i64,
    reason: &str,
) -> JsonValue {
    json!({
        "operation_id": operation_id,
        "source_topic_id": source_topic_id,
        "target_topic_id": target_topic_id,
        "category_id": category_id,
        "moved_reply_count": moved_reply_count,
        "moved_published_reply_count": moved_published_reply_count,
        "resulting_published_reply_count": resulting_published_reply_count,
        "position_offset": position_offset,
        "reason": reason,
    })
}

async fn validate_existing_semantic_event_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    operation: &forum_topic_merge_operation::Model,
) -> ForumResult<()> {
    let event = storage
        .rows::<forum_domain_event::Entity>()
        .filter(forum_domain_event::Column::EventId.eq(operation.event_id))
        .one(txn)
        .await?
        .ok_or_else(|| {
            ForumError::Validation(
                "Forum topic merge operation is missing its semantic event".to_string(),
            )
        })?;
    let expected_payload = topic_merged_payload(
        operation.operation_id,
        operation.source_topic_id,
        operation.target_topic_id,
        operation.category_id,
        operation.moved_reply_count,
        operation.moved_published_reply_count,
        operation.resulting_published_reply_count,
        operation.position_offset,
        &operation.reason,
    );
    if event.aggregate_type != FORUM_TOPIC_MERGED_AGGREGATE_TYPE
        || event.aggregate_id != operation.target_topic_id
        || event.event_type != FORUM_TOPIC_MERGED_EVENT_TYPE
        || event.schema_version != FORUM_TOPIC_MERGED_SCHEMA_VERSION
        || event.actor_id != Some(operation.actor_id)
        || event.payload != expected_payload
    {
        return Err(ForumError::Validation(
            "Forum topic merge operation semantic event does not match its receipt".to_string(),
        ));
    }
    Ok(())
}

async fn load_solution_resolution_audit_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    operation_id: Uuid,
) -> ForumResult<Option<ForumTopicMergeSolutionResolutionAudit>> {
    let row = storage
        .rows::<forum_topic_merge_solution_resolution::Entity>()
        .filter(forum_topic_merge_solution_resolution::Column::OperationId.eq(operation_id))
        .one(txn)
        .await?;
    row.map(|row| {
        let audit = ForumTopicMergeSolutionResolutionAudit {
            source_solution_reply_id: row.source_solution_reply_id,
            target_solution_reply_id: row.target_solution_reply_id,
            selected_solution_reply_id: row.selected_solution_reply_id,
            rejected_solution_reply_id: row.rejected_solution_reply_id,
            rejected_solution_author_id: row.rejected_solution_author_id,
        };
        validate_solution_resolution_audit(&audit)?;
        Ok(audit)
    })
    .transpose()
}

fn validate_solution_resolution_audit(
    audit: &ForumTopicMergeSolutionResolutionAudit,
) -> ForumResult<()> {
    let ids = [
        audit.source_solution_reply_id,
        audit.target_solution_reply_id,
        audit.selected_solution_reply_id,
        audit.rejected_solution_reply_id,
    ];
    if ids.iter().any(|id| id.is_nil())
        || audit.source_solution_reply_id == audit.target_solution_reply_id
        || audit.selected_solution_reply_id == audit.rejected_solution_reply_id
        || !((audit.selected_solution_reply_id == audit.source_solution_reply_id
            && audit.rejected_solution_reply_id == audit.target_solution_reply_id)
            || (audit.selected_solution_reply_id == audit.target_solution_reply_id
                && audit.rejected_solution_reply_id == audit.source_solution_reply_id))
    {
        return Err(ForumError::Validation(
            "Forum topic merge solution-resolution audit is inconsistent".to_string(),
        ));
    }
    Ok(())
}

fn operation_to_result(operation: forum_topic_merge_operation::Model) -> ForumTopicMergeResult {
    ForumTopicMergeResult {
        operation_id: operation.operation_id,
        event_id: operation.event_id,
        source_topic_id: operation.source_topic_id,
        target_topic_id: operation.target_topic_id,
        category_id: operation.category_id,
        actor_id: operation.actor_id,
        reason: operation.reason,
        moved_reply_count: operation.moved_reply_count,
        moved_published_reply_count: operation.moved_published_reply_count,
        resulting_published_reply_count: operation.resulting_published_reply_count,
        position_offset: operation.position_offset,
        merged_at: operation.merged_at.with_timezone(&Utc),
    }
}
