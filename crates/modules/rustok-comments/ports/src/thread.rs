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
