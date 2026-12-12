use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

use crate::dto::{
    CommentListItem, CommentRecord, CommentThreadSummary, CreateCommentInput, ListCommentsFilter,
    SetCommentStatusRequest, SetThreadStatusRequest, UpdateCommentInput,
};

/// A status command has a confirmed failed receipt for its exact actor and input.
/// This is not an attempt-local permission, validation, or admission error.
pub const MODERATION_REJECTED: &str = "comments.moderation_rejected";
/// A confirmed failed status receipt whose original domain failure was a revision conflict.
pub const MODERATION_STALE_REVISION: &str = "comments.moderation_stale_revision";

/// The original command payload, not a new command or a mutable resource read.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "operation", content = "request", rename_all = "snake_case")]
pub enum CommentRecoveryCommand {
    Update(UpdateCommentInput),
    Moderate(SetCommentStatusRequest),
    Delete(Option<i64>),
}

/// A read-only owner observation. Only a matching terminal receipt can
/// produce a Comment or Deleted result.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "outcome", content = "receipt", rename_all = "snake_case")]
pub enum CommentRecoveryOutcome {
    NotTerminal,
    Comment(Box<CommentRecord>),
    Deleted,
}

/// Transport-neutral owner boundary for generic comment threads.
///
/// The Comments module owns the implementation and persistence. Consumers receive
/// only this stable contract; no consumer may construct a local Comments provider
/// or read Comments-owned tables directly.
#[async_trait]
pub trait CommentsThreadPort: Send + Sync {
    async fn create_comment(
        &self,
        context: PortContext,
        request: CreateCommentInput,
    ) -> Result<CommentRecord, PortError>;

    async fn get_comment(
        &self,
        context: PortContext,
        comment_id: Uuid,
        fallback_locale: Option<String>,
    ) -> Result<CommentRecord, PortError>;

    async fn list_comments_for_target(
        &self,
        context: PortContext,
        target_type: String,
        target_id: Uuid,
        filter: ListCommentsFilter,
        fallback_locale: Option<String>,
    ) -> Result<(Vec<CommentListItem>, u64), PortError>;

    /// Public read projection owned by Comments.
    ///
    /// This operation is mandatory on every provider. Provider availability is
    /// selected at the runtime capability boundary; an implementation may not
    /// silently downgrade the contract by inheriting an unavailable stub.
    async fn list_public_comments_for_target(
        &self,
        context: PortContext,
        target_type: String,
        target_id: Uuid,
        filter: ListCommentsFilter,
        fallback_locale: Option<String>,
    ) -> Result<(Vec<CommentListItem>, u64), PortError>;

    async fn update_comment(
        &self,
        context: PortContext,
        comment_id: Uuid,
        request: UpdateCommentInput,
    ) -> Result<CommentRecord, PortError>;

    async fn set_comment_status(
        &self,
        context: PortContext,
        comment_id: Uuid,
        request: SetCommentStatusRequest,
    ) -> Result<CommentRecord, PortError>;

    /// Durable open/close decision for a reviewed thread. Providers without this
    /// capability reject it explicitly rather than bypassing receipt admission.
    async fn set_thread_status(
        &self,
        _context: PortContext,
        _thread_id: Uuid,
        _request: SetThreadStatusRequest,
    ) -> Result<CommentThreadSummary, PortError> {
        Err(PortError::unavailable(
            "comments.thread_status_unsupported",
            "The Comments provider does not support durable thread status commands",
        ))
    }

    async fn delete_comment(
        &self,
        context: PortContext,
        comment_id: Uuid,
        expected_revision: Option<i64>,
    ) -> Result<(), PortError>;

    /// Observe an already recorded command after a consumer's target preflight
    /// fails. The provider must authenticate the original actor and compare the
    /// exact request fingerprint and expected target type. Never admit work.
    /// Older/custom providers fail closed instead of emulating recovery with a
    /// potentially mutating command.
    async fn recover_comment_command(
        &self,
        _context: PortContext,
        _comment_id: Uuid,
        _target_type: String,
        _command: CommentRecoveryCommand,
    ) -> Result<CommentRecoveryOutcome, PortError> {
        Err(PortError::unavailable(
            "comments.recovery_unsupported",
            "The Comments provider does not support receipt recovery",
        ))
    }
}

#[cfg(feature = "server")]
mod in_process {
    use super::*;
    use async_trait::async_trait;
    use rustok_api::{Action, PortActor, PortCallPolicy, PortErrorKind, Resource};
    use rustok_core::events::TransactionalEventBus;
    use rustok_core::{PermissionScope, SecurityActorKind, SecurityContext};
    // Command receipts are distinct from the selected Events delivery profile.
    use rustok_outbox_storage::idempotency::{
        self, Admission, OwnerOperationScope, ReceiptObservation,
    };
    use sea_orm::{DatabaseConnection, TransactionTrait};
    use std::sync::Arc;

    use crate::services::DeletedCommentReceipt;
    use crate::{CommentsError, CommentsService};

    struct InProcessCommentsThreadProvider {
        db: DatabaseConnection,
        service: CommentsService,
    }

    impl std::fmt::Debug for InProcessCommentsThreadProvider {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("InProcessCommentsThreadProvider")
                .finish_non_exhaustive()
        }
    }

    /// Builds the owner-managed in-process comments thread provider for consumers.
    pub fn in_process_comments_thread_port(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> Arc<dyn CommentsThreadPort> {
        Arc::new(InProcessCommentsThreadProvider {
            service: CommentsService::with_event_bus(db.clone(), event_bus),
            db,
        })
    }

    #[derive(serde::Serialize)]
    struct CommentsIdempotencyRequest<'a, T> {
        /// The authenticated transport principal is part of the durable receipt identity.
        /// This prevents a replay from crossing users or service actors inside one tenant.
        actor: &'a PortActor,
        request: &'a T,
    }

    fn bind_idempotency_actor<'a, T: serde::Serialize>(
        context: &'a PortContext,
        request: &'a T,
    ) -> CommentsIdempotencyRequest<'a, T> {
        CommentsIdempotencyRequest {
            actor: &context.actor,
            request,
        }
    }

    #[async_trait]
    impl CommentsThreadPort for InProcessCommentsThreadProvider {
        async fn create_comment(
            &self,
            context: PortContext,
            request: CreateCommentInput,
        ) -> Result<CommentRecord, PortError> {
            context.require_policy(PortCallPolicy::write())?;
            if request.target_type.trim().is_empty() {
                return Err(PortError::validation(
                    "comments.invalid_target_type",
                    "target_type cannot be empty",
                ));
            }
            if request.target_id.is_nil() {
                return Err(PortError::validation(
                    "comments.invalid_target_id",
                    "target_id cannot be nil",
                ));
            }
            if request.parent_comment_id.is_some_and(|id| id.is_nil()) {
                return Err(PortError::validation(
                    "comments.invalid_parent_comment_id",
                    "parent_comment_id cannot be nil",
                ));
            }
            let tenant_id = parse_tenant_id(&context)?;
            let security = SecurityContext::try_from_port_context(&context)?;
            let idempotency_key = required_idempotency_key(&context)?;
            let receipt_request = bind_idempotency_actor(&context, &request);

            let lease = match idempotency::admit(
                &self.db,
                OwnerOperationScope::Tenant(tenant_id),
                "comments",
                idempotency_key,
                "create_comment",
                &receipt_request,
            )
            .await?
            {
                Admission::Run(lease) => lease,
                Admission::Replay(value) => {
                    let record: CommentRecord = serde_json::from_value(value).map_err(|error| {
                        PortError::invariant_violation(
                            "comments.operation_receipt_corrupt",
                            error.to_string(),
                        )
                    })?;
                    return Ok(record);
                }
                Admission::ReplayError(error) => return Err(error),
            };

            let txn = match self.db.begin().await {
                Ok(txn) => txn,
                Err(error) => {
                    let port_error = PortError::unavailable(
                        "comments.operation_begin_failed",
                        error.to_string(),
                    );
                    persist_idempotency_failure(&self.db, lease, &port_error).await;
                    return Err(port_error);
                }
            };
            // Fence a reclaimed lease before any owner-row locks or writes.
            if let Err(error) = idempotency::lock_current(&txn, lease).await {
                rollback_unconfirmed(txn, lease, &error).await?;
                return Err(error);
            }
            let result = self
                .service
                .create_comment_record_in_tx(&txn, tenant_id, security, request)
                .await
                .map_err(comments_error_to_port_error);

            match result {
                Ok(record) => {
                    if let Err(error) = idempotency::complete(&txn, lease, &record).await {
                        rollback_unconfirmed(txn, lease, &error).await?;
                        let retryable = PortError::unavailable(
                            "comments.operation_completion_failed",
                            "Comments receipt completion was not confirmed; retry the same command",
                        );
                        persist_idempotency_failure(&self.db, lease, &retryable).await;
                        tracing::error!(
                            operation_id = %lease.operation_id,
                            %error,
                            "Failed to complete durable Comments create receipt"
                        );
                        return Err(retryable);
                    }
                    let commit_result = txn.commit().await.map_err(|error| {
                        PortError::unavailable(
                            "comments.operation_commit_failed",
                            error.to_string(),
                        )
                    });
                    if let Err(commit_error) = commit_result {
                        persist_idempotency_failure(&self.db, lease, &commit_error).await;
                        return Err(commit_error);
                    }
                    Ok(record)
                }
                Err(error) => {
                    rollback_unconfirmed(txn, lease, &error).await?;
                    persist_idempotency_failure(&self.db, lease, &error).await;
                    Err(error)
                }
            }
        }

        async fn get_comment(
            &self,
            context: PortContext,
            comment_id: Uuid,
            fallback_locale: Option<String>,
        ) -> Result<CommentRecord, PortError> {
            context.require_policy(PortCallPolicy::read())?;
            if comment_id.is_nil() {
                return Err(PortError::validation(
                    "comments.invalid_comment_id",
                    "comment_id cannot be nil",
                ));
            }
            let tenant_id = parse_tenant_id(&context)?;
            self.service
                .get_comment(
                    tenant_id,
                    SecurityContext::try_from_port_context(&context)?,
                    comment_id,
                    &context.locale,
                    fallback_locale.as_deref(),
                )
                .await
                .map_err(comments_error_to_port_error)
        }

        async fn list_comments_for_target(
            &self,
            context: PortContext,
            target_type: String,
            target_id: Uuid,
            filter: ListCommentsFilter,
            fallback_locale: Option<String>,
        ) -> Result<(Vec<CommentListItem>, u64), PortError> {
            context.require_policy(PortCallPolicy::read())?;
            if target_type.trim().is_empty() {
                return Err(PortError::validation(
                    "comments.invalid_target_type",
                    "target_type cannot be empty",
                ));
            }
            if target_id.is_nil() {
                return Err(PortError::validation(
                    "comments.invalid_target_id",
                    "target_id cannot be nil",
                ));
            }
            let tenant_id = parse_tenant_id(&context)?;
            self.service
                .list_comments_for_target(
                    tenant_id,
                    SecurityContext::try_from_port_context(&context)?,
                    &target_type,
                    target_id,
                    filter,
                    fallback_locale.as_deref(),
                )
                .await
                .map_err(comments_error_to_port_error)
        }

        async fn list_public_comments_for_target(
            &self,
            context: PortContext,
            target_type: String,
            target_id: Uuid,
            filter: ListCommentsFilter,
            fallback_locale: Option<String>,
        ) -> Result<(Vec<CommentListItem>, u64), PortError> {
            context.require_policy(PortCallPolicy::read())?;
            if target_type.trim().is_empty() {
                return Err(PortError::validation(
                    "comments.invalid_target_type",
                    "target_type cannot be empty",
                ));
            }
            if target_id.is_nil() {
                return Err(PortError::validation(
                    "comments.invalid_target_id",
                    "target_id cannot be nil",
                ));
            }
            let tenant_id = parse_tenant_id(&context)?;
            crate::public_read::list_public_comments_for_target(
                &self.db,
                tenant_id,
                &target_type,
                target_id,
                filter,
                fallback_locale.as_deref(),
            )
            .await
            .map_err(comments_error_to_port_error)
        }

        async fn update_comment(
            &self,
            context: PortContext,
            comment_id: Uuid,
            request: UpdateCommentInput,
        ) -> Result<CommentRecord, PortError> {
            context.require_policy(PortCallPolicy::write())?;
            if comment_id.is_nil() {
                return Err(PortError::validation(
                    "comments.invalid_comment_id",
                    "comment_id cannot be nil",
                ));
            }
            let tenant_id = parse_tenant_id(&context)?;
            let security = SecurityContext::try_from_port_context(&context)?;
            require_action_scope(&security, Action::Update)?;
            let idempotency_key = required_idempotency_key(&context)?;
            let target_request = (comment_id, &request);
            let receipt_request = bind_idempotency_actor(&context, &target_request);

            let lease = match idempotency::admit(
                &self.db,
                OwnerOperationScope::Tenant(tenant_id),
                "comments",
                idempotency_key,
                "update_comment",
                &receipt_request,
            )
            .await?
            {
                Admission::Run(lease) => lease,
                Admission::Replay(value) => {
                    let record: CommentRecord = serde_json::from_value(value).map_err(|error| {
                        PortError::invariant_violation(
                            "comments.operation_receipt_corrupt",
                            error.to_string(),
                        )
                    })?;
                    self.service
                        .enforce_owned_scope(&security, Action::Update, record.author_id)
                        .map_err(comments_error_to_port_error)?;
                    return Ok(record);
                }
                Admission::ReplayError(error) => return Err(error),
            };

            let txn = match self.db.begin().await {
                Ok(txn) => txn,
                Err(error) => {
                    let port_error = PortError::unavailable(
                        "comments.operation_begin_failed",
                        error.to_string(),
                    );
                    persist_idempotency_failure(&self.db, lease, &port_error).await;
                    return Err(port_error);
                }
            };
            // Fence a reclaimed lease before any owner-row locks or writes.
            if let Err(error) = idempotency::lock_current(&txn, lease).await {
                rollback_unconfirmed(txn, lease, &error).await?;
                return Err(error);
            }
            let result = self
                .service
                .update_comment_in_tx(&txn, tenant_id, security, comment_id, request)
                .await
                .map_err(comments_error_to_port_error);

            match result {
                Ok(record) => {
                    if let Err(error) = idempotency::complete(&txn, lease, &record).await {
                        rollback_unconfirmed(txn, lease, &error).await?;
                        let retryable = PortError::unavailable(
                            "comments.operation_completion_failed",
                            "Comments receipt completion was not confirmed; retry the same command",
                        );
                        persist_idempotency_failure(&self.db, lease, &retryable).await;
                        tracing::error!(
                            operation_id = %lease.operation_id,
                            %error,
                            "Failed to complete durable Comments update receipt"
                        );
                        return Err(retryable);
                    }
                    let commit_result = txn.commit().await.map_err(|error| {
                        PortError::unavailable(
                            "comments.operation_commit_failed",
                            error.to_string(),
                        )
                    });
                    if let Err(commit_error) = commit_result {
                        persist_idempotency_failure(&self.db, lease, &commit_error).await;
                        return Err(commit_error);
                    }
                    Ok(record)
                }
                Err(error) => {
                    rollback_unconfirmed(txn, lease, &error).await?;
                    persist_idempotency_failure(&self.db, lease, &error).await;
                    Err(error)
                }
            }
        }

        async fn delete_comment(
            &self,
            context: PortContext,
            comment_id: Uuid,
            expected_revision: Option<i64>,
        ) -> Result<(), PortError> {
            context.require_policy(PortCallPolicy::write())?;
            if comment_id.is_nil() {
                return Err(PortError::validation(
                    "comments.invalid_comment_id",
                    "comment_id cannot be nil",
                ));
            }
            let tenant_id = parse_tenant_id(&context)?;
            let security = SecurityContext::try_from_port_context(&context)?;
            require_action_scope(&security, Action::Delete)?;
            let idempotency_key = required_idempotency_key(&context)?;

            let target_request = delete_receipt_request(&security, comment_id, expected_revision)?;
            let receipt_request = bind_idempotency_actor(&context, &target_request);
            let lease = match idempotency::admit(
                &self.db,
                OwnerOperationScope::Tenant(tenant_id),
                "comments",
                idempotency_key,
                "delete_comment",
                &receipt_request,
            )
            .await?
            {
                Admission::Run(lease) => lease,
                Admission::Replay(value) => {
                    if !value.is_null()
                        || security.get_scope(Resource::Comments, Action::Delete)
                            != PermissionScope::All
                    {
                        let identity = self
                            .deletion_receipt_identity(tenant_id, comment_id, value)
                            .await?;
                        self.service
                            .enforce_owned_scope(&security, Action::Delete, identity.author_id)
                            .map_err(comments_error_to_port_error)?;
                    }
                    return Ok(());
                }
                Admission::ReplayError(error) => return Err(error),
            };

            let txn = match self.db.begin().await {
                Ok(txn) => txn,
                Err(error) => {
                    let port_error = PortError::unavailable(
                        "comments.operation_begin_failed",
                        error.to_string(),
                    );
                    persist_idempotency_failure(&self.db, lease, &port_error).await;
                    return Err(port_error);
                }
            };
            // Fence a reclaimed lease before any owner-row locks or writes.
            if let Err(error) = idempotency::lock_current(&txn, lease).await {
                rollback_unconfirmed(txn, lease, &error).await?;
                return Err(error);
            }
            let result = self
                .service
                .delete_comment_record_in_tx(
                    &txn,
                    tenant_id,
                    security,
                    comment_id,
                    expected_revision,
                )
                .await
                .map_err(comments_error_to_port_error);

            match result {
                Ok(identity) => {
                    if let Err(error) = idempotency::complete(&txn, lease, &identity).await {
                        rollback_unconfirmed(txn, lease, &error).await?;
                        let retryable = PortError::unavailable(
                            "comments.operation_completion_failed",
                            "Comments receipt completion was not confirmed; retry the same command",
                        );
                        persist_idempotency_failure(&self.db, lease, &retryable).await;
                        tracing::error!(
                            operation_id = %lease.operation_id,
                            %error,
                            "Failed to complete durable Comments delete receipt"
                        );
                        return Err(retryable);
                    }
                    let commit_result = txn.commit().await.map_err(|error| {
                        PortError::unavailable(
                            "comments.operation_commit_failed",
                            error.to_string(),
                        )
                    });
                    if let Err(commit_error) = commit_result {
                        persist_idempotency_failure(&self.db, lease, &commit_error).await;
                        return Err(commit_error);
                    }
                    Ok(())
                }
                Err(error) => {
                    rollback_unconfirmed(txn, lease, &error).await?;
                    persist_idempotency_failure(&self.db, lease, &error).await;
                    Err(error)
                }
            }
        }

        async fn set_comment_status(
            &self,
            context: PortContext,
            comment_id: Uuid,
            request: SetCommentStatusRequest,
        ) -> Result<CommentRecord, PortError> {
            context.require_policy(PortCallPolicy::write())?;
            if comment_id.is_nil() {
                return Err(PortError::validation(
                    "comments.invalid_comment_id",
                    "comment_id cannot be nil",
                ));
            }
            let tenant_id = parse_tenant_id(&context)?;
            let security = SecurityContext::try_from_port_context(&context)?;
            self.service
                .enforce_moderation_scope(&security)
                .map_err(comments_error_to_port_error)?;
            let idempotency_key = required_idempotency_key(&context)?;
            let target_request = (comment_id, &request, &context.locale);
            let receipt_request = bind_idempotency_actor(&context, &target_request);

            let lease = match idempotency::admit(
                &self.db,
                OwnerOperationScope::Tenant(tenant_id),
                "comments",
                idempotency_key,
                "set_comment_status",
                &receipt_request,
            )
            .await?
            {
                Admission::Run(lease) => lease,
                Admission::Replay(value) => {
                    let record: CommentRecord = serde_json::from_value(value).map_err(|error| {
                        PortError::invariant_violation(
                            "comments.operation_receipt_corrupt",
                            error.to_string(),
                        )
                    })?;
                    return Ok(record);
                }
                Admission::ReplayError(error) => return Err(confirmed_moderation_rejection(error)),
            };

            let txn = match self.db.begin().await {
                Ok(txn) => txn,
                Err(error) => {
                    let port_error = PortError::unavailable(
                        "comments.operation_begin_failed",
                        error.to_string(),
                    );
                    persist_idempotency_failure(&self.db, lease, &port_error).await;
                    return Err(port_error);
                }
            };
            // Fence a reclaimed lease before any owner-row locks or writes.
            if let Err(error) = idempotency::lock_current(&txn, lease).await {
                rollback_unconfirmed(txn, lease, &error).await?;
                return Err(error);
            }
            let result = self
                .service
                .set_comment_status_in_tx(
                    &txn,
                    tenant_id,
                    security,
                    comment_id,
                    request.status,
                    request.expected_revision,
                    &context.locale,
                    request.fallback_locale.as_deref(),
                )
                .await
                .map_err(comments_error_to_port_error);

            match result {
                Ok(record) => {
                    if let Err(error) = idempotency::complete(&txn, lease, &record).await {
                        rollback_unconfirmed(txn, lease, &error).await?;
                        let retryable = PortError::unavailable(
                            "comments.operation_completion_failed",
                            "Comments receipt completion was not confirmed; retry the same command",
                        );
                        persist_idempotency_failure(&self.db, lease, &retryable).await;
                        tracing::error!(
                            operation_id = %lease.operation_id,
                            %error,
                            "Failed to complete durable Comments status receipt"
                        );
                        return Err(retryable);
                    }
                    let commit_result = txn.commit().await.map_err(|error| {
                        PortError::unavailable(
                            "comments.operation_commit_failed",
                            error.to_string(),
                        )
                    });
                    if let Err(commit_error) = commit_result {
                        persist_idempotency_failure(&self.db, lease, &commit_error).await;
                        return Err(commit_error);
                    }
                    Ok(record)
                }
                Err(error) => {
                    rollback_unconfirmed(txn, lease, &error).await?;
                    Err(finalize_moderation_failure(&self.db, lease, error).await)
                }
            }
        }

        async fn set_thread_status(
            &self,
            context: PortContext,
            thread_id: Uuid,
            request: SetThreadStatusRequest,
        ) -> Result<CommentThreadSummary, PortError> {
            context.require_policy(PortCallPolicy::write())?;
            if thread_id.is_nil() {
                return Err(PortError::validation(
                    "comments.invalid_thread_id",
                    "thread_id cannot be nil",
                ));
            }
            let tenant_id = parse_tenant_id(&context)?;
            let security = SecurityContext::try_from_port_context(&context)?;
            self.service
                .enforce_moderation_scope(&security)
                .map_err(comments_error_to_port_error)?;
            let idempotency_key = required_idempotency_key(&context)?;
            let target_request = (thread_id, &request);
            let receipt_request = bind_idempotency_actor(&context, &target_request);

            let lease = match idempotency::admit(
                &self.db,
                OwnerOperationScope::Tenant(tenant_id),
                "comments",
                idempotency_key,
                "set_thread_status",
                &receipt_request,
            )
            .await?
            {
                Admission::Run(lease) => lease,
                Admission::Replay(value) => {
                    let record: CommentThreadSummary =
                        serde_json::from_value(value).map_err(|error| {
                            PortError::invariant_violation(
                                "comments.operation_receipt_corrupt",
                                error.to_string(),
                            )
                        })?;
                    return Ok(record);
                }
                Admission::ReplayError(error) => return Err(confirmed_moderation_rejection(error)),
            };

            let txn = match self.db.begin().await {
                Ok(txn) => txn,
                Err(error) => {
                    let port_error = PortError::unavailable(
                        "comments.operation_begin_failed",
                        error.to_string(),
                    );
                    persist_idempotency_failure(&self.db, lease, &port_error).await;
                    return Err(port_error);
                }
            };
            // Fence a reclaimed lease before any owner-row locks or writes.
            if let Err(error) = idempotency::lock_current(&txn, lease).await {
                rollback_unconfirmed(txn, lease, &error).await?;
                return Err(error);
            }
            let result = self
                .service
                .set_thread_status_in_tx(
                    &txn,
                    tenant_id,
                    security,
                    thread_id,
                    request.status,
                    request.expected_revision,
                )
                .await
                .map_err(comments_error_to_port_error);

            match result {
                Ok(record) => {
                    if let Err(error) = idempotency::complete(&txn, lease, &record).await {
                        rollback_unconfirmed(txn, lease, &error).await?;
                        let retryable = PortError::unavailable(
                            "comments.operation_completion_failed",
                            "Comments receipt completion was not confirmed; retry the same command",
                        );
                        persist_idempotency_failure(&self.db, lease, &retryable).await;
                        tracing::error!(
                            operation_id = %lease.operation_id,
                            %error,
                            "Failed to complete durable Comments thread status receipt"
                        );
                        return Err(retryable);
                    }
                    let commit_result = txn.commit().await.map_err(|error| {
                        PortError::unavailable(
                            "comments.operation_commit_failed",
                            error.to_string(),
                        )
                    });
                    if let Err(commit_error) = commit_result {
                        persist_idempotency_failure(&self.db, lease, &commit_error).await;
                        return Err(commit_error);
                    }
                    Ok(record)
                }
                Err(error) => {
                    rollback_unconfirmed(txn, lease, &error).await?;
                    Err(finalize_moderation_failure(&self.db, lease, error).await)
                }
            }
        }

        async fn recover_comment_command(
            &self,
            context: PortContext,
            comment_id: Uuid,
            target_type: String,
            command: CommentRecoveryCommand,
        ) -> Result<CommentRecoveryOutcome, PortError> {
            context.require_policy(PortCallPolicy::write())?;
            if comment_id.is_nil() || target_type.trim().is_empty() {
                return Err(PortError::validation(
                    "comments.recovery_target_invalid",
                    "Invalid comment recovery target",
                ));
            }
            let tenant_id = parse_tenant_id(&context)?;
            let security = SecurityContext::try_from_port_context(&context)?;
            let key = required_idempotency_key(&context)?;
            let scope = OwnerOperationScope::Tenant(tenant_id);
            // Match the original write fingerprint exactly. No admission call
            // is allowed on this recovery path.
            let observed = match &command {
                CommentRecoveryCommand::Update(request) => {
                    require_action_scope(&security, Action::Update)?;
                    let request = (comment_id, request);
                    idempotency::observe_receipt(
                        &self.db,
                        scope,
                        "comments",
                        key,
                        "update_comment",
                        &bind_idempotency_actor(&context, &request),
                    )
                    .await?
                }
                CommentRecoveryCommand::Moderate(request) => {
                    self.service
                        .enforce_moderation_scope(&security)
                        .map_err(comments_error_to_port_error)?;
                    let request = (comment_id, request, &context.locale);
                    idempotency::observe_receipt(
                        &self.db,
                        scope,
                        "comments",
                        key,
                        "set_comment_status",
                        &bind_idempotency_actor(&context, &request),
                    )
                    .await?
                }
                CommentRecoveryCommand::Delete(expected_revision) => {
                    require_action_scope(&security, Action::Delete)?;
                    let request =
                        delete_receipt_request(&security, comment_id, *expected_revision)?;
                    idempotency::observe_receipt(
                        &self.db,
                        scope,
                        "comments",
                        key,
                        "delete_comment",
                        &bind_idempotency_actor(&context, &request),
                    )
                    .await?
                }
            };
            match observed {
                ReceiptObservation::Missing
                | ReceiptObservation::Processing
                | ReceiptObservation::Released => Ok(CommentRecoveryOutcome::NotTerminal),
                ReceiptObservation::Failed(error) => Err(match command {
                    CommentRecoveryCommand::Moderate(_) => confirmed_moderation_rejection(error),
                    _ => error,
                }),
                ReceiptObservation::Completed(value) => match command {
                    CommentRecoveryCommand::Delete(_) => {
                        let identity = self
                            .deletion_receipt_identity(tenant_id, comment_id, value)
                            .await?;
                        require_recovery_target(&identity.target_type, &target_type)?;
                        self.service
                            .enforce_owned_scope(&security, Action::Delete, identity.author_id)
                            .map_err(comments_error_to_port_error)?;
                        Ok(CommentRecoveryOutcome::Deleted)
                    }
                    command => {
                        let record: CommentRecord =
                            serde_json::from_value(value).map_err(receipt_decode_error)?;
                        if record.id != comment_id {
                            return Err(PortError::invariant_violation(
                                "comments.operation_receipt_corrupt",
                                "Comment receipt identity mismatch",
                            ));
                        }
                        require_recovery_target(&record.target_type, &target_type)?;
                        if matches!(command, CommentRecoveryCommand::Update(_)) {
                            self.service
                                .enforce_owned_scope(&security, Action::Update, record.author_id)
                                .map_err(comments_error_to_port_error)?;
                        }
                        Ok(CommentRecoveryOutcome::Comment(Box::new(record)))
                    }
                },
            }
        }
    }

    impl InProcessCommentsThreadProvider {
        async fn deletion_receipt_identity(
            &self,
            tenant_id: Uuid,
            comment_id: Uuid,
            value: serde_json::Value,
        ) -> Result<DeletedCommentReceipt, PortError> {
            // Legacy successful deletion receipts stored null. A surviving
            // tenant-scoped tombstone can still prove their target and author.
            let identity = if value.is_null() {
                self.service
                    .deleted_comment_identity(tenant_id, comment_id)
                    .await
                    .map_err(comments_error_to_port_error)?
                    .ok_or_else(|| {
                        PortError::unavailable(
                            "comments.legacy_deletion_identity_unavailable",
                            "The original deletion target can no longer be established",
                        )
                    })?
            } else {
                serde_json::from_value(value).map_err(receipt_decode_error)?
            };
            if identity.comment_id != comment_id
                || identity.target_id.is_nil()
                || identity.author_id.is_nil()
            {
                return Err(PortError::invariant_violation(
                    "comments.operation_receipt_corrupt",
                    "Deletion receipt identity mismatch",
                ));
            }
            Ok(identity)
        }
    }

    fn receipt_decode_error(error: serde_json::Error) -> PortError {
        PortError::invariant_violation("comments.operation_receipt_corrupt", error.to_string())
    }

    fn require_action_scope(security: &SecurityContext, action: Action) -> Result<(), PortError> {
        if security.get_scope(Resource::Comments, action) == PermissionScope::None {
            return Err(PortError::forbidden(
                "comments.forbidden",
                "Permission denied",
            ));
        }
        Ok(())
    }

    fn require_recovery_target(actual: &str, expected: &str) -> Result<(), PortError> {
        if actual != expected {
            return Err(PortError::not_found(
                "comments.comment_not_found",
                "Comment target does not match",
            ));
        }
        Ok(())
    }

    // Only a confirmed failed receipt is terminal for client recovery.
    // Keep the original domain failure in storage and expose the proof at
    // this operation's port boundary; admission failures never use this code.
    fn confirmed_moderation_rejection(error: PortError) -> PortError {
        if !error.retryable
            && matches!(
                error.kind,
                PortErrorKind::Validation
                    | PortErrorKind::NotFound
                    | PortErrorKind::Conflict
                    | PortErrorKind::Forbidden
            )
        {
            let code = if error.kind == PortErrorKind::Conflict
                && error.code == "comments.stale_revision"
            {
                MODERATION_STALE_REVISION
            } else {
                MODERATION_REJECTED
            };
            PortError::new(
                error.kind,
                code,
                "The moderation decision was rejected without a committed change",
                false,
            )
        } else {
            error
        }
    }

    async fn finalize_moderation_failure(
        db: &DatabaseConnection,
        lease: idempotency::Lease,
        error: PortError,
    ) -> PortError {
        if error.retryable {
            persist_idempotency_failure(db, lease, &error).await;
            return error;
        }
        match idempotency::fail(db, lease, &error).await {
            Ok(()) => confirmed_moderation_rejection(error),
            Err(receipt_error) => {
                tracing::error!(
                    operation_id = %lease.operation_id,
                    %receipt_error,
                    "Comments moderation rejection receipt was not confirmed"
                );
                PortError::unavailable(
                    "comments.moderation_rejection_unconfirmed",
                    "Comments moderation outcome is unknown; retry the same command",
                )
            }
        }
    }

    // Preserve the existing system-compensation fingerprint. Reviewed deletes
    // bind the exact revision in both admission and read-only recovery.
    fn delete_receipt_request(
        security: &SecurityContext,
        comment_id: Uuid,
        expected_revision: Option<i64>,
    ) -> Result<serde_json::Value, PortError> {
        match expected_revision {
            Some(revision) if revision > 0 => Ok(serde_json::json!([comment_id, revision])),
            None if security.actor_kind == SecurityActorKind::System => {
                Ok(serde_json::json!([comment_id]))
            }
            _ => Err(PortError::validation(
                "comments.invalid_expected_revision",
                "A positive expected comment revision is required",
            )),
        }
    }

    fn required_idempotency_key(context: &PortContext) -> Result<&str, PortError> {
        context.idempotency_key.as_deref().ok_or_else(|| {
            PortError::validation(
                "port.idempotency_key_required",
                "write port calls require a non-empty idempotency key",
            )
        })
    }

    /// Never release or finalize a processing receipt while the outcome of
    /// rollback is unknown. Its fenced lease remains recoverable by admission.
    async fn rollback_unconfirmed(
        txn: sea_orm::DatabaseTransaction,
        lease: idempotency::Lease,
        error: &PortError,
    ) -> Result<(), PortError> {
        txn.rollback().await.map_err(|rollback_error| {
            tracing::error!(
                operation_id = %lease.operation_id,
                %error,
                %rollback_error,
                "Comments rollback unconfirmed; leaving the receipt fenced"
            );
            PortError::unavailable(
                "comments.operation_rollback_unconfirmed",
                "Comments operation outcome is unknown; retry the same command",
            )
        })
    }

    async fn persist_idempotency_failure(
        database: &DatabaseConnection,
        lease: idempotency::Lease,
        error: &PortError,
    ) {
        // Only deterministic failures may be replayed as terminal receipts.
        // A transient DB/provider outage, timeout or uncertain commit must
        // release its *processing* lease so that the same command_id can retry.
        // The Outbox release checks both status and lease token, so it cannot
        // erase a concurrently completed write or another worker's claim.
        let result = if error.retryable {
            idempotency::release_retryable(database, lease, error).await
        } else {
            idempotency::fail(database, lease, error).await
        };
        if let Err(receipt_error) = result {
            tracing::error!(
                operation_id = %lease.operation_id,
                %error,
                %receipt_error,
                "Failed to finalize Comments failure receipt safely"
            );
        }
    }

    fn parse_tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
        let tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
            PortError::validation(
                "comments.invalid_tenant_id",
                "comments port context must carry a UUID tenant_id",
            )
        })?;
        if tenant_id.is_nil() {
            return Err(PortError::validation(
                "comments.invalid_tenant_id",
                "comments port context tenant_id cannot be nil",
            ));
        }
        Ok(tenant_id)
    }

    fn comments_error_to_port_error(error: CommentsError) -> PortError {
        match error {
            CommentsError::Database(source) => {
                PortError::unavailable("comments.database", source.to_string())
            }
            CommentsError::EventPublication(message) => {
                PortError::unavailable("comments.event_publication", message)
            }
            CommentsError::CommentNotFound(id) => PortError::new(
                PortErrorKind::NotFound,
                "comments.comment_not_found",
                format!("comment not found: {id}"),
                false,
            ),
            CommentsError::CommentThreadNotFound {
                target_type,
                target_id,
            } => PortError::new(
                PortErrorKind::NotFound,
                "comments.thread_not_found",
                format!("comment thread not found for target {target_type}:{target_id}"),
                false,
            ),
            CommentsError::CommentThreadClosed {
                target_type,
                target_id,
            } => PortError::new(
                PortErrorKind::Conflict,
                "comments.thread_closed",
                format!("comment thread is closed for target {target_type}:{target_id}"),
                false,
            ),
            CommentsError::StaleRevision { .. } => PortError::conflict(
                "comments.stale_revision",
                "Moderation target changed since it was reviewed",
            ),
            CommentsError::Forbidden(message) => PortError::new(
                PortErrorKind::Forbidden,
                "comments.forbidden",
                message,
                false,
            ),
            CommentsError::Validation(message) => {
                PortError::validation("comments.validation", message)
            }
        }
    }

    #[cfg(test)]
    mod idempotency_tests {
        use super::*;

        #[tokio::test]
        async fn transient_failure_allows_same_command_id_to_retry_but_terminal_failure_replays() {
            use rustok_outbox::SysEventsMigration;
            use sea_orm::Database;
            use sea_orm_migration::{MigrationTrait, SchemaManager};

            let db = Database::connect("sqlite::memory:")
                .await
                .expect("sqlite database");
            SysEventsMigration
                .up(&SchemaManager::new(&db))
                .await
                .expect("receipts migration");
            let tenant_id = Uuid::new_v4();
            let request = serde_json::json!({"actor": "commenter", "body": "same"});
            async fn admit_comment(
                db: &sea_orm::DatabaseConnection,
                tenant_id: Uuid,
                request: &serde_json::Value,
                key: &str,
            ) -> Result<Admission, PortError> {
                idempotency::admit(
                    db,
                    OwnerOperationScope::Tenant(tenant_id),
                    "comments",
                    key,
                    "create_comment",
                    request,
                )
                .await
            }

            let lease = match admit_comment(&db, tenant_id, &request, "temporarily-unavailable")
                .await
                .expect("admit")
            {
                Admission::Run(lease) => lease,
                _ => panic!("first admission must run"),
            };
            persist_idempotency_failure(
                &db,
                lease,
                &PortError::unavailable("comments.database", "temporary failure"),
            )
            .await;
            assert!(
                matches!(
                    admit_comment(&db, tenant_id, &request, "temporarily-unavailable")
                        .await
                        .expect("re-admit"),
                    Admission::Run(_)
                ),
                "a retryable failure must not poison the durable command identity"
            );

            let lease = match admit_comment(&db, tenant_id, &request, "invalid-input")
                .await
                .expect("admit")
            {
                Admission::Run(lease) => lease,
                _ => panic!("first admission must run"),
            };
            persist_idempotency_failure(
                &db,
                lease,
                &PortError::validation("comments.validation", "invalid rich text"),
            )
            .await;
            assert!(
                matches!(
                    admit_comment(&db, tenant_id, &request, "invalid-input").await.expect("replay"),
                    Admission::ReplayError(error) if !error.retryable
                ),
                "terminal validation failures must still replay deterministically"
            );
        }

        #[tokio::test]
        async fn moderation_rejection_requires_a_confirmed_failed_receipt() {
            use rustok_outbox::SysEventsMigration;
            use sea_orm::Database;
            use sea_orm_migration::{MigrationTrait, SchemaManager};

            let db = Database::connect("sqlite::memory:").await.unwrap();
            SysEventsMigration
                .up(&SchemaManager::new(&db))
                .await
                .unwrap();
            let tenant = Uuid::new_v4();
            let request = serde_json::json!({"comment": Uuid::new_v4()});
            let scope = OwnerOperationScope::Tenant(tenant);
            let lease = match idempotency::admit(
                &db,
                scope,
                "comments",
                "moderation-test",
                "set_comment_status",
                &request,
            )
            .await
            .unwrap()
            {
                Admission::Run(lease) => lease,
                _ => panic!("expected first admission"),
            };
            let failure = PortError::conflict("comments.stale_revision", "stale revision");
            let stale = idempotency::Lease {
                token: Uuid::new_v4(),
                ..lease
            };
            let unconfirmed = finalize_moderation_failure(&db, stale, failure.clone()).await;
            assert!(unconfirmed.retryable);
            assert_ne!(unconfirmed.code, MODERATION_REJECTED);
            let confirmed = finalize_moderation_failure(&db, lease, failure.clone()).await;
            assert_eq!(confirmed.code, MODERATION_STALE_REVISION);
            assert!(!confirmed.retryable);
            match idempotency::admit(
                &db,
                scope,
                "comments",
                "moderation-test",
                "set_comment_status",
                &request,
            )
            .await
            .unwrap()
            {
                Admission::ReplayError(stored) => {
                    assert_eq!(stored, failure);
                    assert_eq!(confirmed_moderation_rejection(stored), confirmed);
                }
                _ => panic!("expected durable rejection"),
            }
        }

        #[tokio::test]
        async fn thread_status_receipt_replays_original_result_after_opposite_decision() {
            use crate::{CommentThreadStatus, entities::comment_thread};
            use rustok_outbox::SysEventsMigration;
            use sea_orm::{ActiveModelTrait, Database, Set};
            use sea_orm_migration::{MigrationTrait, SchemaManager};

            let db = Database::connect("sqlite::memory:").await.unwrap();
            let manager = SchemaManager::new(&db);
            SysEventsMigration.up(&manager).await.unwrap();
            for migration in crate::migrations::migrations() {
                migration.up(&manager).await.unwrap();
            }
            let tenant_id = Uuid::new_v4();
            let thread_id = Uuid::new_v4();
            let actor = Uuid::new_v4();
            let now = chrono::Utc::now();
            comment_thread::ActiveModel {
                id: Set(thread_id),
                tenant_id: Set(tenant_id),
                target_type: Set("blog_post".into()),
                target_id: Set(Uuid::new_v4()),
                status: Set(CommentThreadStatus::Open),
                status_revision: Set(1),
                comment_count: Set(0),
                last_commented_at: Set(None),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(&db)
            .await
            .unwrap();
            let provider = InProcessCommentsThreadProvider {
                service: CommentsService::new(db.clone()),
                db: db.clone(),
            };
            let context = |actor: Uuid, key: &str| {
                PortContext::new(
                    tenant_id.to_string(),
                    PortActor::user(actor.to_string()),
                    "en",
                    "thread-test",
                )
                .with_claim("comments:moderate")
                .with_role("admin")
                .with_idempotency_key(key)
                .with_deadline(std::time::Duration::from_secs(10))
            };
            let close = SetThreadStatusRequest {
                expected_revision: 1,
                status: CommentThreadStatus::Closed,
            };
            let closed = provider
                .set_thread_status(context(actor, "close"), thread_id, close.clone())
                .await
                .unwrap();
            assert_eq!(closed.status_revision, 2);
            assert_eq!(closed.status, CommentThreadStatus::Closed);
            let opened = provider
                .set_thread_status(
                    context(actor, "open"),
                    thread_id,
                    SetThreadStatusRequest {
                        expected_revision: 2,
                        status: CommentThreadStatus::Open,
                    },
                )
                .await
                .unwrap();
            assert_eq!(opened.status_revision, 3);
            let replay = provider
                .set_thread_status(context(actor, "close"), thread_id, close.clone())
                .await
                .unwrap();
            assert_eq!(replay.status, closed.status);
            assert_eq!(replay.status_revision, closed.status_revision);
            assert_eq!(replay.updated_at, closed.updated_at);

            let other_actor = provider
                .set_thread_status(context(Uuid::new_v4(), "close"), thread_id, close.clone())
                .await
                .unwrap_err();
            assert_ne!(other_actor.code, MODERATION_STALE_REVISION);
            assert_ne!(other_actor.code, MODERATION_REJECTED);
            let changed_input = provider
                .set_thread_status(
                    context(actor, "close"),
                    thread_id,
                    SetThreadStatusRequest {
                        expected_revision: 3,
                        status: CommentThreadStatus::Closed,
                    },
                )
                .await
                .unwrap_err();
            assert_ne!(changed_input.code, MODERATION_STALE_REVISION);
            assert_ne!(changed_input.code, MODERATION_REJECTED);

            for _ in 0..2 {
                let stale = provider
                    .set_thread_status(context(actor, "stale-close"), thread_id, close.clone())
                    .await
                    .unwrap_err();
                assert_eq!(stale.code, MODERATION_STALE_REVISION);
                assert!(!stale.retryable);
            }
            let current = provider
                .set_thread_status(
                    context(actor, "observe-open"),
                    thread_id,
                    SetThreadStatusRequest {
                        expected_revision: 3,
                        status: CommentThreadStatus::Open,
                    },
                )
                .await
                .unwrap();
            assert_eq!(current.status_revision, 3);
            assert_eq!(current.status, CommentThreadStatus::Open);
            assert_eq!(current.updated_at, opened.updated_at);
        }

        #[test]
        fn confirmed_rejection_distinguishes_revision_from_other_conflicts() {
            let stale = PortError::conflict("comments.stale_revision", "stale revision");
            let other = PortError::conflict("comments.thread_closed", "closed thread");
            assert_eq!(
                confirmed_moderation_rejection(stale.clone()).code,
                MODERATION_STALE_REVISION
            );
            assert_eq!(
                confirmed_moderation_rejection(other).code,
                MODERATION_REJECTED
            );
            let retryable = stale.with_retryable(true);
            assert_eq!(confirmed_moderation_rejection(retryable.clone()), retryable);
        }

        #[test]
        fn idempotency_request_binds_principal_identity() {
            let request = serde_json::json!({
                "target_id": Uuid::nil(),
                "body": "same request",
            });
            let user_a = Uuid::new_v4();
            let user_b = Uuid::new_v4();
            let tenant_id = Uuid::new_v4().to_string();

            let context_a = PortContext::new(
                tenant_id.clone(),
                PortActor::user(user_a.to_string()),
                "en",
                "corr-a",
            );
            let context_a_retry = PortContext::new(
                tenant_id.clone(),
                PortActor::user(user_a.to_string()),
                "en",
                "corr-b",
            );
            let context_b = PortContext::new(
                tenant_id,
                PortActor::user(user_b.to_string()),
                "en",
                "corr-c",
            );

            let first = serde_json::to_value(bind_idempotency_actor(&context_a, &request))
                .expect("first receipt identity should serialize");
            let retry = serde_json::to_value(bind_idempotency_actor(&context_a_retry, &request))
                .expect("retry receipt identity should serialize");
            let other = serde_json::to_value(bind_idempotency_actor(&context_b, &request))
                .expect("other principal receipt identity should serialize");

            assert_eq!(first, retry);
            assert_ne!(first, other);
        }

        #[tokio::test]
        async fn in_process_provider_debug_formatting() {
            use sea_orm::Database;
            let db = Database::connect("sqlite::memory:").await.unwrap();
            let provider = InProcessCommentsThreadProvider {
                service: CommentsService::new(db.clone()),
                db,
            };
            let debug = format!("{provider:?}");
            assert!(debug.contains("InProcessCommentsThreadProvider"));
        }
    }
}

#[cfg(feature = "server")]
pub use in_process::in_process_comments_thread_port;
