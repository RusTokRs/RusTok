//! Durable ordinary and AI editorial edit commands share one receipt lifecycle.
//! Preserve the deployed AI operation name and scalar receipt format.

use super::*;
use rustok_api::{PortError, PortErrorKind};
use rustok_core::error::{ErrorKind, RichError};
use rustok_outbox_storage::idempotency::{self, Admission, Lease, OwnerOperationScope};

const EDITORIAL_OPERATION: &str = "update_editorial_draft";
const EDITORIAL_REJECTION: &str = "blog.editorial_edit_rejected";
const UPDATE_OPERATION: &str = "update_post";
const UPDATE_REJECTION: &str = "blog.edit_rejected";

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
        self.run_edit_command(tenant_id, post_id, security, command_id, input, true)
            .await
            .map(|ack| ack.revision)
    }

    pub(super) async fn run_edit_command(
        &self,
        tenant_id: Uuid,
        post_id: Uuid,
        security: SecurityContext,
        command_id: Uuid,
        input: UpdatePostInput,
        editorial_draft_only: bool,
    ) -> BlogResult<EditAcknowledgement> {
        Self::validate_post_identity(tenant_id, post_id)?;
        if command_id.is_nil() {
            return Err(BlogError::validation("Command ID must not be nil"));
        }
        if input.version <= 0 {
            return Err(BlogError::validation("Post version must be positive"));
        }
        if editorial_draft_only && input.scheduled_at.is_changed() {
            return Err(BlogError::validation(
                "Editorial draft copy cannot change the schedule",
            ));
        }

        let actor_id = enforce_create_author(&security, Resource::BlogPosts, Action::Update)?;
        self.authorize_post_update(tenant_id, post_id, &security)
            .await?;
        let (operation, rejection) = if editorial_draft_only {
            (EDITORIAL_OPERATION, EDITORIAL_REJECTION)
        } else {
            (UPDATE_OPERATION, UPDATE_REJECTION)
        };
        let key = idempotency::scoped_caller_idempotency_key(
            "blog",
            tenant_id,
            actor_id,
            operation,
            Some(post_id),
            &command_id.to_string(),
        );
        let lease = match idempotency::admit(
            &self.db,
            OwnerOperationScope::Tenant(tenant_id),
            "blog",
            &key,
            operation,
            &input,
        )
        .await
        .map_err(receipt_error)?
        {
            Admission::Run(lease) => lease,
            Admission::Replay(value) => {
                let ack = if editorial_draft_only {
                    EditAcknowledgement {
                        revision: serde_json::from_value(value)
                            .map_err(|_| BlogError::invariant("Invalid Blog editorial receipt"))?,
                        schedule_changed: false,
                    }
                } else {
                    serde_json::from_value(value)
                        .map_err(|_| BlogError::invariant("Invalid Blog edit receipt"))?
                };
                let advanced = input.version.checked_add(1) == Some(ack.revision);
                if (ack.revision != input.version && !advanced)
                    || (ack.schedule_changed && (!advanced || !input.scheduled_at.is_changed()))
                {
                    return Err(BlogError::invariant("Invalid Blog edit receipt revision"));
                }
                // A completed receipt acknowledges the original command, not a
                // current schedule comparison. A publisher whose permission was
                // revoked cannot replay a committed scheduling mutation.
                let post = self
                    .authorize_post_update(tenant_id, post_id, &security)
                    .await?;
                if ack.schedule_changed {
                    enforce_owned_scope(
                        &security,
                        Resource::BlogPosts,
                        Action::Publish,
                        post.author_id,
                    )?;
                }
                return Ok(ack);
            }
            Admission::ReplayError(error) => {
                if error.code != rejection {
                    return Err(BlogError::invariant(
                        "Invalid Blog editorial rejection receipt",
                    ));
                }
                let public = serde_json::from_str(&error.message).map_err(|_| {
                    BlogError::invariant("Invalid Blog editorial rejection payload")
                })?;
                return Err(rejected(public, editorial_draft_only)?);
            }
        };

        let txn = match self.db.begin().await {
            Ok(txn) => txn,
            Err(error) => return Err(self.release_edit(lease, error.into()).await),
        };
        let result: BlogResult<EditAcknowledgement> = async {
            // Fence stale receipt holders before locking or mutating owner rows.
            idempotency::lock_current(&txn, lease)
                .await
                .map_err(receipt_error)?;
            let ack = self
                .update_post_in_tx(
                    &txn,
                    tenant_id,
                    post_id,
                    security,
                    input,
                    editorial_draft_only,
                )
                .await?;
            if editorial_draft_only {
                idempotency::complete(&txn, lease, &ack.revision).await
            } else {
                idempotency::complete(&txn, lease, &ack).await
            }
            .map_err(receipt_error)?;
            Ok(ack)
        }
        .await;

        match result {
            Ok(ack) => match txn.commit().await {
                Ok(()) => Ok(ack),
                Err(error) => Err(self.release_edit(lease, error.into()).await),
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
                    return Err(self.release_edit(lease, error).await);
                }
                let public = crate::BlogPublicError::from(error);
                let encoded = serde_json::to_string(&public)
                    .map_err(|_| BlogError::invariant("Cannot encode Blog editorial rejection"))?;
                idempotency::fail(&self.db, lease, &PortError::validation(rejection, encoded))
                    .await
                    .map_err(receipt_error)?;
                Err(rejected(public, editorial_draft_only)?)
            }
        }
    }

    async fn release_edit(&self, lease: Lease, error: BlogError) -> BlogError {
        let retryable = PortError::unavailable(
            "blog.edit_unknown",
            "Edit outcome unknown; retry the same command",
        );
        match idempotency::release_retryable(&self.db, lease, &retryable).await {
            Ok(()) => error,
            Err(error) => receipt_error(error),
        }
    }
}

fn rejected(public: crate::BlogPublicError, editorial_draft_only: bool) -> BlogResult<BlogError> {
    let kind = match public.status {
        400 => ErrorKind::Validation,
        403 => ErrorKind::Forbidden,
        404 => ErrorKind::NotFound,
        409 => ErrorKind::Conflict,
        _ => {
            return Err(BlogError::invariant(
                "Invalid Blog editorial rejection status",
            ));
        }
    };
    if public.code.trim().is_empty() || public.message.trim().is_empty() {
        return Err(BlogError::invariant(
            "Invalid Blog editorial rejection outcome",
        ));
    }
    if !editorial_draft_only {
        return Ok(BlogError::EditRejected(Box::new(public)));
    }
    let mut rich = RichError::new(kind, public.message.clone())
        .with_user_message(public.message)
        .with_error_code(public.code);
    rich.status_code = public.status;
    Ok(BlogError::Rich(Box::new(rich)))
}

fn receipt_error(error: PortError) -> BlogError {
    let (kind, message) = match error.kind {
        PortErrorKind::Conflict => (ErrorKind::Conflict, "Blog edit command has different input"),
        PortErrorKind::Validation => (ErrorKind::Validation, "Invalid Blog edit command"),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            ErrorKind::ExternalService,
            "Blog edit is unconfirmed; retry the same command",
        ),
        _ => (
            ErrorKind::Internal,
            "The Blog operation could not be completed",
        ),
    };
    BlogError::Rich(Box::new(
        RichError::new(kind, "Blog edit receipt failed").with_user_message(message),
    ))
}
