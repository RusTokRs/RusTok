use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{
    HostRuntimeContext, PortActorKind, PortCallPolicy, PortContext, PortError, StorageScope,
    bound_table::{PARTITION, begin_storage_write},
};
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;
use rustok_moderation_embedded::{
    ModerationSubjectAdapterBuildError, ModerationSubjectAdapterFactory,
};
use rustok_moderation_ports::{
    ApplyModerationDecisionCommand, ModerationDecisionApplication, ModerationDecisionEffectAction,
    ModerationSubjectAdapterKey, ModerationSubjectCommandPort, ModerationSubjectKind,
    ModerationVisibilityState,
};
use rustok_outbox_storage::idempotency;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, Statement,
};
use uuid::Uuid;

use crate::error::{ForumError, ForumResult};
use crate::services::category_audience::lock_category_tree_in_tx;
use crate::services::projection_invalidation::{
    publish_forum_category_projection_on_postgres_in_tx,
    publish_forum_topic_projection_on_postgres_in_tx,
};
use crate::services::{
    DeleteSnapshotReason, ReplyService, TopicService, apply_publication_change_in_tx,
    lock_topic_solution_scopes_in_tx,
};
use crate::state_machine::ReplyStatus;

pub const FORUM_MODERATION_MODULE: &str = "forum";
const FORUM_OWNER_SLUG: &str = "forum";
const APPLY_MODERATION_DECISION_OPERATION: &str = "apply_moderation_decision";

#[derive(Clone, Copy, Debug)]
pub struct ForumModerationSubjectAdapterFactory {
    kind: ModerationSubjectKind,
}

impl ForumModerationSubjectAdapterFactory {
    pub const fn topic() -> Self {
        Self {
            kind: ModerationSubjectKind::ForumTopic,
        }
    }

    pub const fn reply() -> Self {
        Self {
            kind: ModerationSubjectKind::ForumPost,
        }
    }

    fn adapter_key(self) -> ModerationSubjectAdapterKey {
        // INVARIANT: FORUM_MODERATION_MODULE is a valid compile-time slug constant.
        ModerationSubjectAdapterKey::new(FORUM_MODERATION_MODULE, self.kind)
            .expect("static Forum moderation adapter key is valid: invariant validated at startup")
    }
}

impl ModerationSubjectAdapterFactory for ForumModerationSubjectAdapterFactory {
    fn key(&self) -> ModerationSubjectAdapterKey {
        self.adapter_key()
    }

    fn build(
        &self,
        host: &HostRuntimeContext,
    ) -> Result<Arc<dyn ModerationSubjectCommandPort>, ModerationSubjectAdapterBuildError> {
        Ok(Arc::new(ForumModerationSubjectAdapter {
            db: host.db_clone(),
            event_bus: host.shared_get::<TransactionalEventBus>().ok_or(
                ModerationSubjectAdapterBuildError::CapabilityUnavailable { retryable: false },
            )?,
            key: self.adapter_key(),
        }))
    }
}

#[derive(Clone)]
struct ForumModerationSubjectAdapter {
    event_bus: TransactionalEventBus,
    db: DatabaseConnection,
    key: ModerationSubjectAdapterKey,
}

#[async_trait]
impl ModerationSubjectCommandPort for ForumModerationSubjectAdapter {
    fn key(&self) -> ModerationSubjectAdapterKey {
        self.key.clone()
    }

    async fn apply_moderation_decision(
        &self,
        context: PortContext,
        command: ApplyModerationDecisionCommand,
    ) -> Result<ModerationDecisionApplication, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        validate_trusted_caller(&context)?;
        validate_command_for_adapter(&self.key, &command)?;
        let storage = parse_storage_scope(&context)?;
        let actor_id = trusted_actor_uuid(&context);

        let expected_idempotency_key = command.decision_id.to_string();
        if context.idempotency_key.as_deref() != Some(expected_idempotency_key.as_str()) {
            return Err(PortError::validation(
                "forum.moderation_decision_idempotency_mismatch",
                "moderation decision UUID must equal the port idempotency key",
            ));
        }

        let lease = match idempotency::admit(
            &self.db,
            storage.into(),
            FORUM_OWNER_SLUG,
            expected_idempotency_key.as_str(),
            APPLY_MODERATION_DECISION_OPERATION,
            &command,
        )
        .await?
        {
            idempotency::Admission::Run(lease) => lease,
            idempotency::Admission::Replay(value) => return decode_replay(value, &command),
            idempotency::Admission::ReplayError(error) => return Err(error),
        };

        let result = self.execute_apply(storage, actor_id, lease, &command).await;
        if let Err(error) = &result {
            // Retryable storage/serialization failures leave the processing lease
            // reclaimable instead of freezing a transient failure into the
            // decision's immutable replay result.
            if !error.retryable {
                let fail_res = idempotency::fail(&self.db, lease, error).await;
                if let Err(receipt_error) = fail_res {
                    tracing::error!(
                        operation_id = %lease.operation_id,
                        error = %receipt_error.message,
                        "failed to persist Forum moderation application failure receipt"
                    );
                }
            }
        }
        result
    }
}

impl ForumModerationSubjectAdapter {
    async fn execute_apply(
        &self,
        storage: StorageScope,
        actor_id: Option<Uuid>,
        lease: idempotency::Lease,
        command: &ApplyModerationDecisionCommand,
    ) -> Result<ModerationDecisionApplication, PortError> {
        // The platform writer reserves SQLite before any read and uses
        // READ COMMITTED on PostgreSQL, preserving the Outbox clock fence.
        let transaction = begin_storage_write(&self.db)
            .await
            .map_err(database_error)?;
        let result = async {
            let application = apply_inside_transaction(
                &self.event_bus,
                &transaction,
                storage,
                actor_id,
                &self.key,
                command,
            )
            .await?;
            idempotency::complete(&transaction, lease, &application).await?;
            Ok(application)
        }
        .await;
        match result {
            Ok(application) => {
                transaction.commit().await.map_err(database_error)?;
                Ok(application)
            }
            Err(error) => {
                if let Err(rollback_err) = transaction.rollback().await {
                    tracing::warn!(
                        error = %rollback_err,
                        "forum moderation rollback failed; transaction will be dropped"
                    );
                }
                Err(error)
            }
        }
    }
}

async fn apply_inside_transaction(
    event_bus: &TransactionalEventBus,
    transaction: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    key: &ModerationSubjectAdapterKey,
    command: &ApplyModerationDecisionCommand,
) -> Result<ModerationDecisionApplication, PortError> {
    lock_active_subject_and_revision(transaction, storage, key.kind(), command.subject.id).await?;
    let reviewed_revision =
        current_subject_revision(transaction, storage, key.kind(), command.subject.id).await?;
    if reviewed_revision != command.subject.revision {
        return Err(PortError::conflict(
            "forum.moderation_subject_revision_conflict",
            "Forum subject changed after the moderation decision was reviewed",
        ));
    }

    let changed = match (key.kind(), &command.effect.action) {
        (_, ModerationDecisionEffectAction::NoDomainMutation) => false,
        (
            ModerationSubjectKind::ForumTopic,
            ModerationDecisionEffectAction::Lock {
                effective_until: None,
            },
        ) => {
            let topic = TopicService::find_topic_in_tx(transaction, storage, command.subject.id)
                .await
                .map_err(forum_error)?;
            if topic.is_locked {
                false
            } else {
                TopicService::set_locked_in_tx(transaction, storage, command.subject.id, true)
                    .await
                    .map_err(forum_error)?;
                publish_forum_topic_projection_on_postgres_in_tx(
                    Some(event_bus),
                    transaction,
                    storage,
                    actor_id,
                    command.subject.id,
                )
                .await
                .map_err(forum_error)?;
                true
            }
        }
        (
            ModerationSubjectKind::ForumTopic,
            ModerationDecisionEffectAction::Lock {
                effective_until: Some(_),
            },
        ) => {
            return Err(PortError::validation(
                "forum.moderation_temporary_lock_unsupported",
                "Forum does not yet own an expiry-safe moderation lock state",
            ));
        }
        (
            ModerationSubjectKind::ForumPost,
            ModerationDecisionEffectAction::SetVisibility {
                state: ModerationVisibilityState::Hidden,
            },
        ) => apply_reply_hidden_effect_in_tx(
            event_bus,
            transaction,
            storage,
            actor_id,
            command.subject.id,
        )
        .await
        .map_err(forum_error)?,
        (
            ModerationSubjectKind::ForumPost,
            ModerationDecisionEffectAction::SetVisibility {
                state: ModerationVisibilityState::Removed,
            },
        ) => apply_reply_removed_effect_in_tx(
            event_bus,
            transaction,
            storage,
            actor_id,
            command.subject.id,
        )
        .await
        .map_err(forum_error)?,
        (ModerationSubjectKind::ForumPost, ModerationDecisionEffectAction::RejectPublication) => {
            apply_reply_rejected_effect_in_tx(
                event_bus,
                transaction,
                storage,
                actor_id,
                command.subject.id,
            )
            .await
            .map_err(forum_error)?
        }
        _ => {
            return Err(PortError::validation(
                "forum.moderation_effect_unsupported",
                "the requested moderation effect is not supported by this Forum subject adapter",
            ));
        }
    };

    let applied_revision =
        current_subject_revision(transaction, storage, key.kind(), command.subject.id).await?;
    if changed && applied_revision <= reviewed_revision {
        return Err(PortError::invariant_violation(
            "forum.moderation_subject_revision_not_advanced",
            "Forum mutation did not advance the moderation subject revision",
        ));
    }
    if !changed && applied_revision != reviewed_revision {
        return Err(PortError::conflict(
            "forum.moderation_subject_revision_changed_during_application",
            "Forum subject revision changed during moderation application",
        ));
    }

    Ok(ModerationDecisionApplication {
        decision_id: command.decision_id,
        subject: command.subject.clone(),
        applied_revision,
        applied_at: Utc::now(),
    })
}

async fn apply_reply_hidden_effect_in_tx(
    event_bus: &TransactionalEventBus,
    transaction: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    reply_id: Uuid,
) -> ForumResult<bool> {
    apply_reply_non_public_status_effect_in_tx(
        event_bus,
        transaction,
        storage,
        actor_id,
        reply_id,
        ReplyStatus::Hidden,
    )
    .await
}

async fn apply_reply_rejected_effect_in_tx(
    event_bus: &TransactionalEventBus,
    transaction: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    reply_id: Uuid,
) -> ForumResult<bool> {
    apply_reply_non_public_status_effect_in_tx(
        event_bus,
        transaction,
        storage,
        actor_id,
        reply_id,
        ReplyStatus::Rejected,
    )
    .await
}

async fn apply_reply_non_public_status_effect_in_tx(
    event_bus: &TransactionalEventBus,
    transaction: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    reply_id: Uuid,
    target: ReplyStatus,
) -> ForumResult<bool> {
    let reply = ReplyService::find_reply_in_tx(transaction, storage, reply_id).await?;
    if reply.status == target {
        return Ok(false);
    }

    reply.status.validate_transition(&target)?;
    let topic_id = reply.topic_id;
    let old_status = reply.status.to_string();
    ReplyService::set_status_in_tx(transaction, storage, reply_id, target).await?;

    let changed_category_id = if reply.status == ReplyStatus::Approved {
        Some(apply_publication_change_in_tx(transaction, storage, &reply, false).await?)
    } else {
        None
    };

    event_bus
        .publish_in_tx(
            transaction,
            storage.for_adapter(),
            actor_id,
            DomainEvent::ForumReplyStatusChanged {
                reply_id,
                topic_id,
                old_status,
                new_status: target.to_string(),
                moderator_id: actor_id,
            },
        )
        .await?;

    if let Some(category_id) = changed_category_id {
        publish_forum_category_projection_on_postgres_in_tx(
            Some(event_bus),
            transaction,
            storage,
            actor_id,
            category_id,
        )
        .await?;
    }
    publish_forum_topic_projection_on_postgres_in_tx(
        Some(event_bus),
        transaction,
        storage,
        actor_id,
        topic_id,
    )
    .await?;

    Ok(true)
}

async fn apply_reply_removed_effect_in_tx(
    event_bus: &TransactionalEventBus,
    transaction: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    reply_id: Uuid,
) -> ForumResult<bool> {
    let outcome = ReplyService::remove_in_tx(
        transaction,
        storage,
        reply_id,
        DeleteSnapshotReason::Moderation,
    )
    .await?;

    event_bus
        .publish_in_tx(
            transaction,
            storage.for_adapter(),
            actor_id,
            DomainEvent::ForumReplyStatusChanged {
                reply_id,
                topic_id: outcome.topic_id,
                old_status: outcome.old_status.to_string(),
                new_status: ReplyStatus::Deleted.to_string(),
                moderator_id: actor_id,
            },
        )
        .await?;

    if outcome.was_public {
        publish_forum_category_projection_on_postgres_in_tx(
            Some(event_bus),
            transaction,
            storage,
            actor_id,
            outcome.category_id,
        )
        .await?;
    }
    if outcome.was_public || outcome.solution_removed {
        publish_forum_topic_projection_on_postgres_in_tx(
            Some(event_bus),
            transaction,
            storage,
            actor_id,
            outcome.topic_id,
        )
        .await?;
    }

    Ok(true)
}

async fn lock_active_subject_and_revision(
    transaction: &DatabaseTransaction,
    storage: StorageScope,
    kind: ModerationSubjectKind,
    subject_id: Uuid,
) -> Result<(), PortError> {
    let backend = transaction.get_database_backend();
    let subject_table = subject_table(kind)?;
    let (revision_table, revision_id_column) = revision_table(kind)?;

    lock_category_tree_in_tx(transaction, storage.for_adapter())
        .await
        .map_err(forum_error)?;
    let parent_topic_id =
        lock_subject_parent_scopes_in_tx(transaction, storage, kind, subject_id).await?;

    match backend {
        DatabaseBackend::Postgres => {
            let subject_sql = format!(
                "SELECT id FROM {subject_table} WHERE {PARTITION} = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE"
            );
            let subject = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    subject_sql,
                    vec![storage.for_adapter().into(), subject_id.into()],
                ))
                .await
                .map_err(database_error)?;
            if subject.is_none() {
                return Err(subject_unavailable());
            }

            let revision_sql = format!(
                "SELECT revision FROM {revision_table} WHERE {PARTITION} = $1 AND {revision_id_column} = $2 FOR UPDATE"
            );
            let revision = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    revision_sql,
                    vec![storage.for_adapter().into(), subject_id.into()],
                ))
                .await
                .map_err(database_error)?;
            if revision.is_none() {
                return Err(missing_revision_state());
            }
        }
        DatabaseBackend::Sqlite => {
            // The writer was reserved before parent admission. Verify the
            // revision/source without changing their canonical state.
            let revision_sql = format!(
                "SELECT revision FROM {revision_table} WHERE {PARTITION} = ? AND {revision_id_column} = ?"
            );
            let revision = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    revision_sql,
                    vec![storage.for_adapter().into(), subject_id.into()],
                ))
                .await
                .map_err(database_error)?;
            if revision.is_none() {
                return Err(missing_revision_state());
            }

            let subject_sql = format!(
                "SELECT id FROM {subject_table} WHERE {PARTITION} = ? AND id = ? AND deleted_at IS NULL"
            );
            let subject = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    subject_sql,
                    vec![storage.for_adapter().into(), subject_id.into()],
                ))
                .await
                .map_err(database_error)?;
            if subject.is_none() {
                return Err(subject_unavailable());
            }
        }
        _ => {
            return Err(PortError::unavailable(
                "forum.moderation_database_backend_unsupported",
                "Forum moderation application database backend is unsupported",
            ));
        }
    }
    if kind == ModerationSubjectKind::ForumPost {
        let reply = ReplyService::find_reply_in_tx(transaction, storage, subject_id)
            .await
            .map_err(forum_error)?;
        if reply.topic_id != parent_topic_id {
            return Err(PortError::conflict(
                "forum.moderation_subject_parent_changed",
                "Forum reply moved while its moderation scope was being acquired",
            ));
        }
    }

    Ok(())
}

// Never acquire a reply/revision before its parent topic/solution scope. Direct
// deletion, content edits and reply-moving owners acquire these in this order.
async fn lock_subject_parent_scopes_in_tx(
    transaction: &DatabaseTransaction,
    storage: StorageScope,
    kind: ModerationSubjectKind,
    subject_id: Uuid,
) -> Result<Uuid, PortError> {
    let backend = transaction.get_database_backend();
    let topic_id = if kind == ModerationSubjectKind::ForumPost {
        let row = transaction.query_one_raw(Statement::from_sql_and_values(
            backend,
            format!("SELECT topic_id FROM forum_replies WHERE {PARTITION} = $1 AND id = $2 AND deleted_at IS NULL"),
            vec![storage.for_adapter().into(), subject_id.into()],
        )).await.map_err(database_error)?.ok_or_else(subject_unavailable)?;
        row.try_get::<Uuid>("", "topic_id")
            .map_err(database_error)?
    } else {
        subject_id
    };
    let topic_sql = match backend {
        DatabaseBackend::Postgres => {
            format!(
                "SELECT id FROM forum_topics WHERE {PARTITION} = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE"
            )
        }
        DatabaseBackend::Sqlite => {
            format!(
                "SELECT id FROM forum_topics WHERE {PARTITION} = $1 AND id = $2 AND deleted_at IS NULL"
            )
        }
        _ => {
            return Err(PortError::unavailable(
                "forum.moderation_database_backend_unsupported",
                "Forum moderation application database backend is unsupported",
            ));
        }
    };
    if transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            topic_sql,
            vec![storage.for_adapter().into(), topic_id.into()],
        ))
        .await
        .map_err(database_error)?
        .is_none()
    {
        return Err(subject_unavailable());
    }
    if kind == ModerationSubjectKind::ForumPost {
        lock_topic_solution_scopes_in_tx(transaction, storage, &[topic_id])
            .await
            .map_err(forum_error)?;
    }
    Ok(topic_id)
}

pub(crate) async fn current_subject_revision(
    transaction: &DatabaseTransaction,
    storage: StorageScope,
    kind: ModerationSubjectKind,
    subject_id: Uuid,
) -> Result<i64, PortError> {
    let backend = transaction.get_database_backend();
    let (table, id_column) = revision_table(kind)?;
    let sql = match backend {
        DatabaseBackend::Postgres => {
            format!("SELECT revision FROM {table} WHERE {PARTITION} = $1 AND {id_column} = $2")
        }
        DatabaseBackend::Sqlite => {
            format!("SELECT revision FROM {table} WHERE {PARTITION} = ? AND {id_column} = ?")
        }
        _ => {
            return Err(PortError::unavailable(
                "forum.moderation_database_backend_unsupported",
                "Forum moderation application database backend is unsupported",
            ));
        }
    };

    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![storage.for_adapter().into(), subject_id.into()],
        ))
        .await
        .map_err(database_error)?
        .ok_or_else(missing_revision_state)?;
    let revision: i64 = row.try_get("", "revision").map_err(database_error)?;
    if revision <= 0 {
        return Err(PortError::invariant_violation(
            "forum.moderation_subject_revision_invalid",
            "Forum moderation subject revision must be positive",
        ));
    }
    Ok(revision)
}

fn subject_table(kind: ModerationSubjectKind) -> Result<&'static str, PortError> {
    match kind {
        ModerationSubjectKind::ForumTopic => Ok("forum_topics"),
        ModerationSubjectKind::ForumPost => Ok("forum_replies"),
        _ => Err(subject_mismatch()),
    }
}

fn revision_table(kind: ModerationSubjectKind) -> Result<(&'static str, &'static str), PortError> {
    match kind {
        ModerationSubjectKind::ForumTopic => {
            Ok(("forum_topic_moderation_subject_revisions", "topic_id"))
        }
        ModerationSubjectKind::ForumPost => {
            Ok(("forum_reply_moderation_subject_revisions", "reply_id"))
        }
        _ => Err(subject_mismatch()),
    }
}

fn validate_command_for_adapter(
    key: &ModerationSubjectAdapterKey,
    command: &ApplyModerationDecisionCommand,
) -> Result<(), PortError> {
    if command.decision_id.is_nil() || command.subject.id.is_nil() || command.subject.revision <= 0
    {
        return Err(PortError::validation(
            "forum.moderation_identity_invalid",
            "moderation decision and Forum subject identities must be non-nil and revisioned",
        ));
    }
    if command.subject.module != key.module() || command.subject.kind != key.kind() {
        return Err(subject_mismatch());
    }
    if command.decision_hash.len() != 64
        || !command
            .decision_hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(PortError::validation(
            "forum.moderation_decision_hash_invalid",
            "moderation decision hash must be canonical lowercase SHA-256 hex",
        ));
    }
    command
        .effect
        .validate_for_decision_kind(command.decision_kind)
        .map_err(|_| {
            PortError::validation(
                "forum.moderation_effect_invalid",
                "moderation decision kind and effect are incompatible",
            )
        })?;
    Ok(())
}

fn validate_trusted_caller(context: &PortContext) -> Result<(), PortError> {
    match &context.actor.kind {
        PortActorKind::Service | PortActorKind::System => Ok(()),
        PortActorKind::User => Err(PortError::forbidden(
            "forum.moderation_application_caller_forbidden",
            "Forum moderation decision application is restricted to trusted orchestration callers",
        )),
    }
}

fn trusted_actor_uuid(context: &PortContext) -> Option<Uuid> {
    Uuid::parse_str(context.actor.id.trim())
        .ok()
        .filter(|actor_id| !actor_id.is_nil())
}

fn parse_storage_scope(context: &PortContext) -> Result<StorageScope, PortError> {
    StorageScope::from_port(context).map_err(|_| {
        PortError::validation(
            "forum.moderation_tenant_invalid",
            "moderation application storage identity must be a non-nil UUID",
        )
    })
}

fn decode_replay(
    value: serde_json::Value,
    command: &ApplyModerationDecisionCommand,
) -> Result<ModerationDecisionApplication, PortError> {
    let application: ModerationDecisionApplication =
        serde_json::from_value(value).map_err(|_| {
            PortError::invariant_violation(
                "forum.moderation_application_receipt_corrupt",
                "stored Forum moderation application receipt is invalid",
            )
        })?;
    if application.validate().is_err()
        || application.decision_id != command.decision_id
        || application.subject != command.subject
        || (matches!(
            command.effect.action,
            ModerationDecisionEffectAction::NoDomainMutation
        ) && application.applied_revision != command.subject.revision)
    {
        return Err(PortError::invariant_violation(
            "forum.moderation_application_receipt_corrupt",
            "stored Forum moderation application receipt does not match the admitted decision",
        ));
    }
    Ok(application)
}

fn forum_error(error: ForumError) -> PortError {
    match error {
        ForumError::TopicNotFound(_)
        | ForumError::ReplyNotFound(_)
        | ForumError::TopicDeleted
        | ForumError::ReplyDeleted => subject_unavailable(),
        ForumError::Validation(_)
        | ForumError::InvalidTopicTransition(_)
        | ForumError::InvalidReplyTransition(_) => PortError::conflict(
            "forum.moderation_domain_state_conflict",
            "Forum subject state conflicts with the moderation decision",
        ),
        ForumError::Forbidden(_) => PortError::forbidden(
            "forum.moderation_domain_forbidden",
            "Forum subject moderation operation is not permitted",
        ),
        other if other.is_retryable() => PortError::unavailable(
            "forum.moderation_domain_unavailable",
            "Forum moderation application is temporarily unavailable",
        ),
        _ => PortError::invariant_violation(
            "forum.moderation_domain_invariant",
            "Forum moderation application could not be completed safely",
        ),
    }
}

fn database_error(_error: sea_orm::DbErr) -> PortError {
    PortError::unavailable(
        "forum.moderation_database_unavailable",
        "Forum moderation application storage is temporarily unavailable",
    )
}

fn subject_unavailable() -> PortError {
    PortError::not_found(
        "forum.moderation_subject_unavailable",
        "Forum moderation subject is unavailable",
    )
}

fn missing_revision_state() -> PortError {
    PortError::invariant_violation(
        "forum.moderation_subject_revision_missing",
        "Forum moderation subject revision state is missing",
    )
}

fn subject_mismatch() -> PortError {
    PortError::validation(
        "forum.moderation_subject_mismatch",
        "moderation decision does not target this Forum subject adapter",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortActor;
    use rustok_moderation_ports::{
        ModerationDecisionEffect, ModerationDecisionKind, ModerationReasonCode,
        ModerationSubjectRef,
    };

    fn command(kind: ModerationSubjectKind) -> ApplyModerationDecisionCommand {
        ApplyModerationDecisionCommand {
            decision_id: Uuid::new_v4(),
            subject: ModerationSubjectRef {
                module: FORUM_MODERATION_MODULE.to_string(),
                kind,
                id: Uuid::new_v4(),
                revision: 1,
            },
            decision_kind: ModerationDecisionKind::Warning,
            reason_code: ModerationReasonCode::Other,
            effect: ModerationDecisionEffect::v1(ModerationDecisionEffectAction::NoDomainMutation)
                .expect("valid effect"),
            decision_hash: "a".repeat(64),
        }
    }

    #[test]
    fn adapter_accepts_only_matching_subject_kind() {
        let factory = ForumModerationSubjectAdapterFactory::topic();
        let topic = command(ModerationSubjectKind::ForumTopic);
        assert!(validate_command_for_adapter(&factory.adapter_key(), &topic).is_ok());
        let reply = command(ModerationSubjectKind::ForumPost);
        assert!(validate_command_for_adapter(&factory.adapter_key(), &reply).is_err());
    }

    #[test]
    fn replay_receipt_must_match_the_admitted_decision() {
        let mut reviewed = command(ModerationSubjectKind::ForumPost);
        reviewed.subject.revision = 4;
        let application = ModerationDecisionApplication {
            decision_id: reviewed.decision_id,
            subject: reviewed.subject.clone(),
            applied_revision: reviewed.subject.revision,
            applied_at: Utc::now(),
        };
        let value = serde_json::to_value(&application).unwrap();
        assert_eq!(decode_replay(value, &reviewed).unwrap(), application);
        let mut foreign_decision = application.clone();
        foreign_decision.decision_id = Uuid::new_v4();
        let mut foreign_subject = application.clone();
        foreign_subject.subject.id = Uuid::new_v4();
        let mut foreign_review = application.clone();
        foreign_review.subject.revision -= 1;
        let mut regressed = application.clone();
        regressed.applied_revision -= 1;
        let mut unexpected_advance = application.clone();
        unexpected_advance.applied_revision += 1;
        for receipt in [
            foreign_decision,
            foreign_subject,
            foreign_review,
            regressed,
            unexpected_advance,
        ] {
            let error =
                decode_replay(serde_json::to_value(receipt).unwrap(), &reviewed).unwrap_err();
            assert_eq!(error.code, "forum.moderation_application_receipt_corrupt");
        }
    }

    #[test]
    fn trusted_scope_is_non_nil_and_preserves_the_wire_partition() {
        let mut context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::service("rustok-moderation"),
            "en",
            "scope-test",
        );
        let expected = Uuid::parse_str(&context.tenant_id).unwrap();
        assert!(parse_storage_scope(&context).unwrap().matches(expected));
        for invalid in [
            Uuid::nil().to_string(),
            "not-a-uuid".to_string(),
            format!(" {expected} "),
        ] {
            context.tenant_id = invalid;
            assert_eq!(
                parse_storage_scope(&context).unwrap_err().code,
                "forum.moderation_tenant_invalid"
            );
        }
    }

    #[test]
    fn direct_user_callers_are_rejected() {
        let context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            Uuid::new_v4().to_string(),
        );
        assert!(validate_trusted_caller(&context).is_err());
    }
}
