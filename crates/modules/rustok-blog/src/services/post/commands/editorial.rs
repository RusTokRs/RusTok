//! Idempotent AI editorial edits. The ordinary editor and the AI adapter
//! share the same transaction-level post command.

use super::*;
use rustok_api::{PortError, PortErrorKind};
use rustok_core::error::{ErrorKind, RichError};
use rustok_outbox_storage::idempotency::{self, Admission, Lease, OwnerOperationScope};

const OPERATION: &str = "update_editorial_draft";
const REJECTION: &str = "blog.editorial_edit_rejected";

impl PostService {
    /// Edit an unscheduled draft with a caller-retained identity. Return the
    /// original committed revision, not a newer read of the aggregate.
    #[instrument(skip(self, security, input))]
    pub async fn update_editorial_draft(
        &self,
        tenant_id: Uuid,
        post_id: Uuid,
        security: SecurityContext,
        command_id: Uuid,
        input: UpdatePostInput,
    ) -> BlogResult<i32> {
        Self::validate_post_identity(tenant_id, post_id)?;
        if command_id.is_nil() {
            return Err(BlogError::validation("Command ID must not be nil"));
        }
        if input.version <= 0 {
            return Err(BlogError::validation("Post version must be positive"));
        }
        if input.scheduled_at.is_changed() {
            return Err(BlogError::validation(
                "Editorial draft copy cannot change the schedule",
            ));
        }

        let actor_id = enforce_create_author(&security, Resource::BlogPosts, Action::Update)?;
        self.authorize_post_update(tenant_id, post_id, &security).await?;
        let key = idempotency::scoped_caller_idempotency_key(
            "blog",
            tenant_id,
            actor_id,
            OPERATION,
            Some(post_id),
            &command_id.to_string(),
        );
        let lease = match idempotency::admit(
            &self.db,
            OwnerOperationScope::Tenant(tenant_id),
            "blog",
            &key,
            OPERATION,
            &input,
        )
        .await
        .map_err(receipt_error)?
        {
            Admission::Run(lease) => lease,
            Admission::Replay(value) => {
                let revision: i32 = serde_json::from_value(value)
                    .map_err(|_| BlogError::invariant("Invalid Blog editorial receipt"))?;
                if revision != input.version && input.version.checked_add(1) != Some(revision) {
                    return Err(BlogError::invariant("Invalid Blog editorial receipt revision"));
                }
                return Ok(revision);
            }
            Admission::ReplayError(error) => {
                if error.code != REJECTION {
                    return Err(BlogError::invariant("Invalid Blog editorial rejection receipt"));
                }
                let public = serde_json::from_str(&error.message)
                    .map_err(|_| BlogError::invariant("Invalid Blog editorial rejection payload"))?;
                return Err(rejected(public)?);
            }
        };

        let txn = match self.db.begin().await {
            Ok(txn) => txn,
            Err(error) => return Err(self.release_editorial_edit(lease, error.into()).await),
        };
        let result: BlogResult<i32> = async {
            // Fence stale receipt holders before locking or mutating owner rows.
            idempotency::lock_current(&txn, lease).await.map_err(receipt_error)?;
            let revision = self
                .update_post_in_tx(&txn, tenant_id, post_id, security, input, true)
                .await?;
            idempotency::complete(&txn, lease, &revision)
                .await
                .map_err(receipt_error)?;
            Ok(revision)
        }
        .await;

        match result {
            Ok(revision) => match txn.commit().await {
                Ok(()) => Ok(revision),
                Err(error) => Err(self.release_editorial_edit(lease, error.into()).await),
            },
            Err(error) => {
                // An unconfirmed rollback leaves the receipt fenced for recovery.
                txn.rollback().await?;
                if !matches!(
                    error,
                    BlogError::Validation(_)
                        | BlogError::Forbidden(_)
                        | BlogError::AuthorRequired
                        | BlogError::DuplicateSlug { .. }
                        | BlogError::PostNotFound(_)
                        | BlogError::CategoryNotFound(_)
                        | BlogError::TaxonomyTermNotFound(_)
                        | BlogError::Conflict(_)
                ) {
                    return Err(self.release_editorial_edit(lease, error).await);
                }
                let public = crate::BlogPublicError::from(error);
                let encoded = serde_json::to_string(&public)
                    .map_err(|_| BlogError::invariant("Cannot encode Blog editorial rejection"))?;
                idempotency::fail(&self.db, lease, &PortError::validation(REJECTION, encoded))
                    .await
                    .map_err(receipt_error)?;
                Err(rejected(public)?)
            }
        }
    }

    async fn release_editorial_edit(&self, lease: Lease, error: BlogError) -> BlogError {
        let retryable = PortError::unavailable(
            "blog.editorial_edit_unknown",
            "Editorial edit outcome unknown; retry the same command",
        );
        match idempotency::release_retryable(&self.db, lease, &retryable).await {
            Ok(()) => error,
            Err(error) => receipt_error(error),
        }
    }
}

fn rejected(public: crate::BlogPublicError) -> BlogResult<BlogError> {
    let kind = match public.status {
        400 => ErrorKind::Validation,
        403 => ErrorKind::Forbidden,
        404 => ErrorKind::NotFound,
        409 => ErrorKind::Conflict,
        _ => return Err(BlogError::invariant("Invalid Blog editorial rejection status")),
    };
    if public.code.trim().is_empty() || public.message.trim().is_empty() {
        return Err(BlogError::invariant("Invalid Blog editorial rejection outcome"));
    }
    let mut rich = RichError::new(kind, public.message.clone())
        .with_user_message(public.message)
        .with_error_code(public.code);
    rich.status_code = public.status;
    Ok(BlogError::Rich(Box::new(rich)))
}

fn receipt_error(error: PortError) -> BlogError {
    let (kind, message) = match error.kind {
        PortErrorKind::Conflict => (ErrorKind::Conflict, "Editorial edit command has different input"),
        PortErrorKind::Validation => (ErrorKind::Validation, "Invalid editorial edit command"),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            ErrorKind::ExternalService,
            "Editorial edit is unconfirmed; retry the same command",
        ),
        _ => (ErrorKind::Internal, "The Blog operation could not be completed"),
    };
    BlogError::Rich(Box::new(
        RichError::new(kind, "Blog editorial receipt failed").with_user_message(message),
    ))
}
