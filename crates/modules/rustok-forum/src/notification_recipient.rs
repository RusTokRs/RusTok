use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, StorageScope};
use rustok_core::SecurityContext;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{ForumError, ForumResult};
use crate::services::ForumTopicAudienceViewer;

pub const MAX_FORUM_NOTIFICATION_RECIPIENT_PERMISSION_CLAIMS: usize = 512;
const MAX_RECIPIENT_LOOKUP_DURATION: Duration = Duration::from_secs(5);

pub const FORUM_NOTIFICATION_RECIPIENT_CONTEXT_CAPABILITY: &str =
    "forum_notification_recipient_context";
pub const FORUM_NOTIFICATION_RECIPIENT_CONTEXT_CAPABILITY_UNAVAILABLE: &str =
    "FORUM_NOTIFICATION_RECIPIENT_CONTEXT_CAPABILITY_UNAVAILABLE";

/// Exact tenant-bound recipient identity requested by an asynchronous Forum
/// notification consumer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumNotificationRecipientContextRequest {
    pub tenant_id: Uuid,
    pub recipient_id: Uuid,
}

impl ForumNotificationRecipientContextRequest {
    pub fn new(storage: StorageScope, recipient_id: Uuid) -> ForumResult<Self> {
        if recipient_id.is_nil() {
            return Err(ForumError::Validation(
                "Forum notification recipient user must not be nil".to_string(),
            ));
        }
        Ok(Self {
            tenant_id: storage.for_adapter(),
            recipient_id,
        })
    }
}

/// Host-owned lookup for the exact recipient principal snapshot used by a
/// deferred notification operation.
///
/// The host returns a normal `PortContext`; Forum validates its tenant, actor,
/// deadline, role and permission claims before using it. Implementations must
/// not return a broader system or service principal for a user recipient.
#[async_trait]
pub trait ForumNotificationRecipientContextPort: Send + Sync {
    async fn resolve_forum_notification_recipient_context(
        &self,
        context: PortContext,
        request: ForumNotificationRecipientContextRequest,
    ) -> Result<PortContext, PortError>;
}

pub type SharedForumNotificationRecipientContextPort =
    Arc<dyn ForumNotificationRecipientContextPort>;

/// Validated recipient authority plus the same bounded context that may be
/// forwarded to trust, channel or group facts owners.
#[derive(Clone, Debug)]
pub struct ForumNotificationRecipientContext {
    pub security: SecurityContext,
    pub port_context: PortContext,
}

impl ForumNotificationRecipientContext {
    pub fn into_topic_viewer(self) -> ForumResult<ForumTopicAudienceViewer> {
        ForumTopicAudienceViewer::authenticated(self.security, self.port_context)
    }
}

/// Fail-closed recipient context composition for asynchronous notification
/// consumers. Provider absence is a typed capability gap; provider failures
/// preserve retryability through `ForumError::CapabilityFailure`.
#[derive(Clone, Default)]
pub struct ForumNotificationRecipientContextResolver {
    port: Option<SharedForumNotificationRecipientContextPort>,
}

impl ForumNotificationRecipientContextResolver {
    pub fn new(port: Option<SharedForumNotificationRecipientContextPort>) -> Self {
        Self { port }
    }

    pub async fn resolve(
        &self,
        caller_context: PortContext,
        storage: StorageScope,
        recipient_id: Uuid,
    ) -> ForumResult<ForumNotificationRecipientContext> {
        let request = ForumNotificationRecipientContextRequest::new(storage, recipient_id)?;
        validate_caller_context(&caller_context, storage)?;

        let Some(port) = &self.port else {
            return Err(ForumError::capability_unavailable(
                FORUM_NOTIFICATION_RECIPIENT_CONTEXT_CAPABILITY,
                FORUM_NOTIFICATION_RECIPIENT_CONTEXT_CAPABILITY_UNAVAILABLE,
            ));
        };
        let budget = Duration::from_millis(caller_context.deadline_ms.unwrap_or(0))
            .min(MAX_RECIPIENT_LOOKUP_DURATION);
        let deadline = tokio::time::Instant::now() + budget;
        let request_context = caller_context.with_deadline(budget);
        let mut recipient_context = tokio::time::timeout_at(
            deadline,
            port.resolve_forum_notification_recipient_context(request_context.clone(), request),
        )
        .await
        .map_err(|_| recipient_timeout())?
        .map_err(map_recipient_context_port_error)?;
        validate_recipient_context(&recipient_context, storage, recipient_id, &request_context)?;
        // A returned snapshot may never reset the request's elapsed budget.
        let remaining = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .min(Duration::from_millis(
                recipient_context.deadline_ms.unwrap_or(0),
            ));
        if remaining.as_millis() == 0 {
            return Err(recipient_timeout());
        }
        recipient_context = recipient_context.with_deadline(remaining);

        let security = SecurityContext::try_from_port_context(&recipient_context)
            .map_err(map_recipient_context_port_error)?;
        if security.user_id != Some(recipient_id) {
            return Err(ForumError::Validation(
                "Forum notification recipient authority does not match the requested user"
                    .to_string(),
            ));
        }

        Ok(ForumNotificationRecipientContext {
            security,
            port_context: recipient_context,
        })
    }
}

fn validate_caller_context(context: &PortContext, storage: StorageScope) -> ForumResult<()> {
    context
        .require_policy(PortCallPolicy::read())
        .map_err(map_recipient_context_port_error)?;
    validate_context_storage(context, storage, "caller")?;
    if !matches!(
        context.actor.kind,
        PortActorKind::System | PortActorKind::Service
    ) || context.actor.id.trim().is_empty()
    {
        return Err(ForumError::Validation(
            "Forum notification recipient lookup requires a system or service caller".to_string(),
        ));
    }
    Ok(())
}

fn validate_recipient_context(
    context: &PortContext,
    storage: StorageScope,
    recipient_id: Uuid,
    caller: &PortContext,
) -> ForumResult<()> {
    context
        .require_policy(PortCallPolicy::read())
        .map_err(map_recipient_context_port_error)?;
    validate_context_storage(context, storage, "recipient")?;
    if context.actor.kind != PortActorKind::User {
        return Err(ForumError::Validation(
            "Forum notification recipient context requires a user actor".to_string(),
        ));
    }
    let actor_id = Uuid::parse_str(&context.actor.id).map_err(|_| {
        ForumError::Validation("Forum notification recipient context actor is invalid".to_string())
    })?;
    if actor_id != recipient_id {
        return Err(ForumError::Validation(
            "Forum notification recipient context actor does not match the requested user"
                .to_string(),
        ));
    }
    if context.locale != caller.locale
        || context.channel != caller.channel
        || context.correlation_id != caller.correlation_id
        || context.causation_id != caller.causation_id
        || context.traceparent != caller.traceparent
        || context.idempotency_key.is_some()
        || context.deadline_ms > caller.deadline_ms
    {
        return Err(ForumError::Validation(
            "Forum notification recipient returned a substituted caller context".into(),
        ));
    }
    if context.claims.len() > MAX_FORUM_NOTIFICATION_RECIPIENT_PERMISSION_CLAIMS
        || context.claims.iter().any(|claim| claim.len() > 128)
        || context.roles.len() != 1
    {
        return Err(ForumError::Validation(
            "Forum notification recipient authority exceeded its bound".into(),
        ));
    }
    Ok(())
}

fn validate_context_storage(
    context: &PortContext,
    storage: StorageScope,
    label: &str,
) -> ForumResult<()> {
    if StorageScope::from_port(context).ok() != Some(storage) {
        return Err(ForumError::Validation(format!(
            "Forum notification recipient {label} context storage does not match the request"
        )));
    }
    Ok(())
}

fn recipient_timeout() -> ForumError {
    map_recipient_context_port_error(PortError::timeout(
        "forum.notification_recipient_context.timeout",
        "Forum recipient authority lookup exceeded its deadline",
    ))
}

fn map_recipient_context_port_error(error: PortError) -> ForumError {
    ForumError::capability_failure(
        FORUM_NOTIFICATION_RECIPIENT_CONTEXT_CAPABILITY,
        error.code,
        error.message,
        error.retryable,
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rustok_api::{Permission, PortActor};
    use rustok_core::UserRole;

    use super::*;

    #[derive(Clone)]
    struct StaticRecipientContextPort {
        context: PortContext,
    }

    #[async_trait]
    impl ForumNotificationRecipientContextPort for StaticRecipientContextPort {
        async fn resolve_forum_notification_recipient_context(
            &self,
            _context: PortContext,
            _request: ForumNotificationRecipientContextRequest,
        ) -> Result<PortContext, PortError> {
            Ok(self.context.clone())
        }
    }

    fn caller_context(tenant_id: Uuid) -> PortContext {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::system(),
            "en",
            "forum-notification-recipient-test",
        )
        .with_deadline(Duration::from_secs(5))
    }

    fn recipient_context(tenant_id: Uuid, recipient_id: Uuid) -> PortContext {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::user(recipient_id.to_string()),
            "en",
            "forum-notification-recipient-test",
        )
        .with_claim(Permission::FORUM_TOPICS_READ.to_string())
        .with_role("customer")
        .with_deadline(Duration::from_secs(5))
    }

    #[tokio::test]
    async fn recipient_context_resolver_builds_exact_topic_viewer() {
        let tenant_id = Uuid::new_v4();
        let recipient_id = Uuid::new_v4();
        let resolver = ForumNotificationRecipientContextResolver::new(Some(Arc::new(
            StaticRecipientContextPort {
                context: recipient_context(tenant_id, recipient_id),
            },
        )));

        let resolved = resolver
            .resolve(
                caller_context(tenant_id),
                StorageScope::try_from(tenant_id).unwrap(),
                recipient_id,
            )
            .await
            .expect("exact recipient context should resolve");
        assert_eq!(resolved.security.user_id, Some(recipient_id));
        assert_eq!(resolved.security.role, UserRole::Customer);
        assert!(
            resolved
                .into_topic_viewer()
                .expect("recipient authority should build an authenticated topic viewer")
                .is_authenticated()
        );
    }

    #[tokio::test]
    async fn recipient_context_resolver_rejects_foreign_actor() {
        let tenant_id = Uuid::new_v4();
        let recipient_id = Uuid::new_v4();
        let resolver = ForumNotificationRecipientContextResolver::new(Some(Arc::new(
            StaticRecipientContextPort {
                context: recipient_context(tenant_id, Uuid::new_v4()),
            },
        )));

        let error = resolver
            .resolve(
                caller_context(tenant_id),
                StorageScope::try_from(tenant_id).unwrap(),
                recipient_id,
            )
            .await
            .expect_err("foreign recipient context must fail closed");
        assert_eq!(error.stable_code(), "FORUM_VALIDATION_FAILED");
    }

    #[tokio::test]
    async fn recipient_resolver_refuses_substituted_scope_channel_and_extended_budget() {
        let tenant = Uuid::new_v4();
        let storage = StorageScope::try_from(tenant).unwrap();
        let actor = Uuid::new_v4();
        let caller = caller_context(tenant).with_channel("support");
        let mut valid = recipient_context(tenant, actor).with_channel("support");
        let mut foreign = valid.clone();
        foreign.tenant_id = Uuid::new_v4().to_string();
        let mut wrong_channel = valid.clone();
        wrong_channel.channel = Some("private".into());
        let mut extended = valid.clone();
        extended.deadline_ms = Some(10_000);
        let mut too_many = valid.clone();
        too_many.claims = vec![
            Permission::FORUM_TOPICS_READ.to_string();
            MAX_FORUM_NOTIFICATION_RECIPIENT_PERMISSION_CLAIMS + 1
        ];
        for returned in [foreign, wrong_channel, extended, too_many] {
            let resolver = ForumNotificationRecipientContextResolver::new(Some(Arc::new(
                StaticRecipientContextPort { context: returned },
            )));
            assert!(matches!(
                resolver.resolve(caller.clone(), storage, actor).await,
                Err(ForumError::Validation(_))
            ));
        }
        // The accepted proof preserves its exact scope and channel and cannot
        // restart a provider-returned deadline.
        valid.deadline_ms = Some(1000);
        let resolver = ForumNotificationRecipientContextResolver::new(Some(Arc::new(
            StaticRecipientContextPort { context: valid },
        )));
        let exact = resolver.resolve(caller, storage, actor).await.unwrap();
        assert!(storage.matches(Uuid::parse_str(&exact.port_context.tenant_id).unwrap()));
        assert_eq!(exact.port_context.channel.as_deref(), Some("support"));
        assert!(exact.port_context.deadline_ms.unwrap() <= 1000);
    }

    struct StalledRecipientPort;
    #[async_trait]
    impl ForumNotificationRecipientContextPort for StalledRecipientPort {
        async fn resolve_forum_notification_recipient_context(
            &self,
            _: PortContext,
            _: ForumNotificationRecipientContextRequest,
        ) -> Result<PortContext, PortError> {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Err(PortError::unavailable(
                "test.unexpected",
                "provider should have timed out",
            ))
        }
    }

    #[tokio::test]
    async fn recipient_context_resolver_times_out_stalled_owner() {
        let tenant = Uuid::new_v4();
        let resolver =
            ForumNotificationRecipientContextResolver::new(Some(Arc::new(StalledRecipientPort)));
        let result = resolver
            .resolve(
                caller_context(tenant).with_deadline(Duration::from_millis(20)),
                StorageScope::try_from(tenant).unwrap(),
                Uuid::new_v4(),
            )
            .await;
        assert!(
            matches!(result, Err(ForumError::CapabilityFailure { retryable: true, source_code, .. })
            if source_code == "forum.notification_recipient_context.timeout")
        );
    }

    #[tokio::test]
    async fn recipient_context_resolver_reports_missing_capability() {
        let tenant_id = Uuid::new_v4();
        let recipient_id = Uuid::new_v4();
        let error = ForumNotificationRecipientContextResolver::default()
            .resolve(
                caller_context(tenant_id),
                StorageScope::try_from(tenant_id).unwrap(),
                recipient_id,
            )
            .await
            .expect_err("missing recipient context provider must be explicit");
        assert_eq!(
            error.stable_code(),
            FORUM_NOTIFICATION_RECIPIENT_CONTEXT_CAPABILITY_UNAVAILABLE
        );
    }
}
