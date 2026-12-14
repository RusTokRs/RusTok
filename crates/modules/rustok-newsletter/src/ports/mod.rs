//! Cross-boundary port definitions and implementations for the newsletter module.

use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{
    HostRuntimeContext, Permission, PortActorKind, PortContext, PortError,
    has_effective_permission, module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_outbox_storage::idempotency::{self, Admission, OwnerOperationScope};
use sea_orm::{ActiveModelTrait, DatabaseConnection, TransactionTrait};
use uuid::Uuid;

use crate::dto::{CreateCampaignInput, ScheduleCampaignInput, SubscribeInput};
use crate::model::{ContentSourceSlug, NewsletterContentItem, SubscriberStatus};
use crate::provider::ContentProviderRegistry;
use crate::services::{CampaignService, SubscriberService};

/// Typed port for subscriber management operations.
///
/// Used by admin UI and external integrations to manage newsletter subscribers
/// through a stable, transport-neutral contract.
#[async_trait]
pub trait NewsletterSubscriberPort: Send + Sync {
    /// Subscribe an email address to the newsletter.
    async fn subscribe(
        &self,
        context: PortContext,
        tenant_id: Uuid,
        email: String,
        name: Option<String>,
    ) -> Result<Uuid, PortError>;

    /// Confirm a pending subscription.
    async fn confirm(
        &self,
        context: PortContext,
        tenant_id: Uuid,
        subscriber_id: Uuid,
    ) -> Result<(), PortError>;

    /// Unsubscribe an email address.
    async fn unsubscribe(
        &self,
        context: PortContext,
        tenant_id: Uuid,
        subscriber_id: Uuid,
    ) -> Result<(), PortError>;

    /// Get subscriber status.
    async fn status(
        &self,
        context: PortContext,
        tenant_id: Uuid,
        subscriber_id: Uuid,
    ) -> Result<SubscriberStatus, PortError>;
}

/// Typed port for campaign operations.
///
/// The host must construct the context from an authenticated, tenant-bound
/// user and current effective grants. The adapter checks those grants for
/// each operation. Caller-supplied claims and service actors are not supported.
#[async_trait]
pub trait NewsletterCampaignPort: Send + Sync {
    /// Create a new draft campaign. This operation requires a non-empty
    /// idempotency key. Retries of the same request return the original ID.
    async fn create_campaign(
        &self,
        context: PortContext,
        title: String,
        subject: String,
        content_sources: Vec<ContentSourceSlug>,
    ) -> Result<Uuid, PortError>;

    /// Schedule a campaign for delivery.
    async fn schedule_campaign(
        &self,
        context: PortContext,
        campaign_id: Uuid,
        scheduled_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), PortError>;

    /// Cancel a scheduled campaign.
    async fn cancel_campaign(
        &self,
        context: PortContext,
        campaign_id: Uuid,
    ) -> Result<(), PortError>;

    /// Fetch content items for a campaign from registered providers.
    async fn fetch_campaign_content(
        &self,
        context: PortContext,
        campaign_id: Uuid,
    ) -> Result<Vec<NewsletterContentItem>, PortError>;
}

/// Port implementation for subscriber management operations.
pub struct SubscriberPortImpl {
    db: DatabaseConnection,
}

impl SubscriberPortImpl {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl NewsletterSubscriberPort for SubscriberPortImpl {
    async fn subscribe(
        &self,
        _context: PortContext,
        tenant_id: Uuid,
        email: String,
        name: Option<String>,
    ) -> Result<Uuid, PortError> {
        if tenant_id.is_nil() {
            return Err(PortError {
                kind: rustok_api::PortErrorKind::Validation,
                code: "newsletter.invalid_tenant_id".to_string(),
                message: "Tenant ID must not be nil".to_string(),
                retryable: false,
            });
        }
        let service = SubscriberService::new(self.db.clone());
        let input = SubscribeInput {
            email: email.clone(),
            name,
            locale: None,
        };
        match service.subscribe(tenant_id, input).await {
            Ok(response) => Ok(response.id),
            Err(crate::NewsletterError::DuplicateSubscriber(_)) => {
                let existing = service
                    .find_by_email(tenant_id, &email)
                    .await
                    .map_err(map_newsletter_error)?
                    .ok_or_else(|| PortError {
                        kind: rustok_api::PortErrorKind::Conflict,
                        code: "newsletter.duplicate_subscriber".to_string(),
                        message: format!("subscriber already exists: {email}"),
                        retryable: false,
                    })?;
                Ok(existing.id)
            }
            Err(err) => Err(map_newsletter_error(err)),
        }
    }

    async fn confirm(
        &self,
        _context: PortContext,
        tenant_id: Uuid,
        subscriber_id: Uuid,
    ) -> Result<(), PortError> {
        if tenant_id.is_nil() || subscriber_id.is_nil() {
            return Err(PortError {
                kind: rustok_api::PortErrorKind::Validation,
                code: "newsletter.invalid_id".to_string(),
                message: "Tenant ID and Subscriber ID must not be nil".to_string(),
                retryable: false,
            });
        }
        let service = SubscriberService::new(self.db.clone());
        service
            .confirm(tenant_id, subscriber_id)
            .await
            .map_err(map_newsletter_error)
    }

    async fn unsubscribe(
        &self,
        _context: PortContext,
        tenant_id: Uuid,
        subscriber_id: Uuid,
    ) -> Result<(), PortError> {
        if tenant_id.is_nil() || subscriber_id.is_nil() {
            return Err(PortError {
                kind: rustok_api::PortErrorKind::Validation,
                code: "newsletter.invalid_id".to_string(),
                message: "Tenant ID and Subscriber ID must not be nil".to_string(),
                retryable: false,
            });
        }
        let service = SubscriberService::new(self.db.clone());
        service
            .unsubscribe(tenant_id, subscriber_id)
            .await
            .map_err(map_newsletter_error)
    }

    async fn status(
        &self,
        _context: PortContext,
        tenant_id: Uuid,
        subscriber_id: Uuid,
    ) -> Result<SubscriberStatus, PortError> {
        if tenant_id.is_nil() || subscriber_id.is_nil() {
            return Err(PortError {
                kind: rustok_api::PortErrorKind::Validation,
                code: "newsletter.invalid_id".to_string(),
                message: "Tenant ID and Subscriber ID must not be nil".to_string(),
                retryable: false,
            });
        }
        let service = SubscriberService::new(self.db.clone());
        let response = service
            .get(tenant_id, subscriber_id)
            .await
            .map_err(map_newsletter_error)?;
        Ok(response.status)
    }
}

/// Resolve the embedded port after the host applies the module's typed extensions.
pub fn campaign_port_from_host(
    host: &HostRuntimeContext,
) -> Option<Arc<dyn NewsletterCampaignPort>> {
    let factory = host.shared_get::<NewsletterCampaignFactory>()?;
    (factory.0)(host)
}

#[derive(Clone, Copy)]
pub(crate) struct NewsletterCampaignFactory(
    pub fn(&HostRuntimeContext) -> Option<Arc<dyn NewsletterCampaignPort>>,
);

pub(crate) fn embedded_campaign_port(
    host: &HostRuntimeContext,
) -> Option<Arc<dyn NewsletterCampaignPort>> {
    Some(Arc::new(CampaignPortImpl {
        db: host.db_clone(),
        policy: host.shared_get::<SharedModuleEffectivePolicyReader>()?,
        content_registry: host.shared_get::<Arc<ContentProviderRegistry>>(),
    }))
}

struct CampaignPortImpl {
    db: DatabaseConnection,
    policy: SharedModuleEffectivePolicyReader,
    content_registry: Option<Arc<ContentProviderRegistry>>,
}

impl CampaignPortImpl {
    async fn admit(
        &self,
        context: &PortContext,
        required: Permission,
    ) -> Result<(Uuid, Uuid), PortError> {
        let (tenant_id, user_id) = admit_campaign(context, required)?;
        let policy = self.policy.0.resolve(tenant_id).await.map_err(|_| {
            PortError::unavailable(
                "newsletter.policy_unavailable",
                "Module policy is unavailable",
            )
        })?;
        if !policy
            .decisions
            .iter()
            .any(|decision| decision.module_slug == "newsletter" && decision.enabled)
        {
            return Err(PortError::forbidden(
                "newsletter.module_disabled",
                "Newsletter is not enabled for this tenant",
            ));
        }
        Ok((tenant_id, user_id))
    }

    async fn create_once(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        caller_key: &str,
        input: CreateCampaignInput,
    ) -> Result<Uuid, PortError> {
        // Validate before reserving a receipt. On a replay the new draft model
        // is discarded; only the original, committed receipt ID is returned.
        let draft = CampaignService::prepare_draft(tenant_id, input.clone())
            .map_err(map_newsletter_error)?;
        const OWNER: &str = "newsletter";
        const OPERATION: &str = "create_campaign";
        let key = idempotency::scoped_caller_idempotency_key(
            OWNER, tenant_id, actor_id, OPERATION, None, caller_key,
        );
        let lease = match idempotency::admit(
            &self.db,
            OwnerOperationScope::Tenant(tenant_id),
            OWNER,
            &key,
            OPERATION,
            &input,
        )
        .await?
        {
            Admission::Run(lease) => lease,
            Admission::Replay(value) => {
                return serde_json::from_value::<Uuid>(value)
                    .ok()
                    .filter(|id| !id.is_nil())
                    .ok_or_else(|| {
                        PortError::invariant_violation(
                            "newsletter.invalid_create_receipt",
                            "Campaign creation receipt has an invalid ID",
                        )
                    });
            }
            Admission::ReplayError(error) => return Err(error),
        };

        let unknown = || {
            PortError::unavailable(
                "newsletter.create_outcome_unknown",
                "Campaign creation not confirmed; retry with the same key",
            )
        };
        let tx = match self.db.begin().await {
            Ok(tx) => tx,
            Err(_) => {
                tracing::warn!("Newsletter draft transaction could not start");
                let retryable = unknown();
                idempotency::release_retryable(&self.db, lease, &retryable).await?;
                return Err(retryable);
            }
        };
        let result = async {
            idempotency::lock_current(&tx, lease).await?;
            let created = draft.insert(&tx).await.map_err(|_| {
                tracing::warn!("Newsletter draft insert failed");
                unknown()
            })?;
            idempotency::complete(&tx, lease, &created.id).await?;
            Ok::<_, PortError>(created.id)
        }
        .await;
        match result {
            Ok(id) => {
                // A failed commit response does not prove rollback. Retain the
                // fenced lease; a later retry either replays or reclaims it.
                tx.commit().await.map_err(|_| {
                    tracing::warn!("Newsletter draft commit was not confirmed");
                    unknown()
                })?;
                Ok(id)
            }
            Err(error) => {
                tx.rollback().await.map_err(|_| {
                    tracing::warn!("Newsletter draft rollback was not confirmed");
                    unknown()
                })?;
                if error.retryable {
                    idempotency::release_retryable(&self.db, lease, &error).await?;
                }
                Err(error)
            }
        }
    }
}

#[async_trait]
impl NewsletterCampaignPort for CampaignPortImpl {
    async fn create_campaign(
        &self,
        context: PortContext,
        title: String,
        subject: String,
        content_sources: Vec<ContentSourceSlug>,
    ) -> Result<Uuid, PortError> {
        let (tenant_id, actor_id) = self.admit(&context, Permission::NEWSLETTER_CREATE).await?;
        let key = context
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| {
                PortError::validation(
                    "port.idempotency_key_required",
                    "Campaign creation requires a non-empty idempotency key",
                )
            })?;
        if key.len() > 191 {
            return Err(PortError::validation(
                "newsletter.invalid_idempotency_key",
                "Campaign creation idempotency key exceeds 191 bytes",
            ));
        }
        let input = CreateCampaignInput {
            title,
            subject,
            preheader: None,
            content_sources: content_sources
                .into_iter()
                .map(|s| s.as_str().to_string())
                .collect(),
            segment_id: None,
        };
        self.create_once(tenant_id, actor_id, key, input).await
    }

    async fn schedule_campaign(
        &self,
        context: PortContext,
        campaign_id: Uuid,
        scheduled_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), PortError> {
        let (tenant_id, _) = self.admit(&context, Permission::NEWSLETTER_UPDATE).await?;
        if campaign_id.is_nil() {
            return Err(PortError::validation(
                "newsletter.invalid_id",
                "Campaign ID must not be nil",
            ));
        }
        let service = CampaignService::new(self.db.clone());
        let input = ScheduleCampaignInput { scheduled_at };
        service
            .schedule(tenant_id, campaign_id, input)
            .await
            .map_err(map_newsletter_error)?;
        Ok(())
    }

    async fn cancel_campaign(
        &self,
        context: PortContext,
        campaign_id: Uuid,
    ) -> Result<(), PortError> {
        let (tenant_id, _) = self.admit(&context, Permission::NEWSLETTER_UPDATE).await?;
        if campaign_id.is_nil() {
            return Err(PortError::validation(
                "newsletter.invalid_id",
                "Campaign ID must not be nil",
            ));
        }
        let service = CampaignService::new(self.db.clone());
        service
            .cancel(tenant_id, campaign_id)
            .await
            .map_err(map_newsletter_error)?;
        Ok(())
    }

    async fn fetch_campaign_content(
        &self,
        context: PortContext,
        campaign_id: Uuid,
    ) -> Result<Vec<NewsletterContentItem>, PortError> {
        let (tenant_id, _) = self.admit(&context, Permission::NEWSLETTER_READ).await?;
        if campaign_id.is_nil() {
            return Err(PortError::validation(
                "newsletter.invalid_id",
                "Campaign ID must not be nil",
            ));
        }
        let Some(registry) = &self.content_registry else {
            return Err(PortError::unavailable(
                "newsletter.content_registry_unavailable",
                "Newsletter content providers are not configured",
            ));
        };

        let service = CampaignService::new(self.db.clone());
        let campaign = service
            .get(tenant_id, campaign_id)
            .await
            .map_err(map_newsletter_error)?;

        let slugs: Vec<ContentSourceSlug> = campaign
            .content_sources
            .iter()
            .map(|s| {
                ContentSourceSlug::new(s).map_err(|err| PortError {
                    kind: rustok_api::PortErrorKind::Validation,
                    code: "newsletter.invalid_content_source_slug".to_string(),
                    message: format!("invalid content source slug `{s}`: {err}"),
                    retryable: false,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        registry
            .fetch_for_sources(tenant_id, &slugs, None, None, 10)
            .await
            .map_err(|err| PortError {
                kind: rustok_api::PortErrorKind::Unavailable,
                code: "newsletter.content_fetch_failed".to_string(),
                message: err.to_string(),
                retryable: true,
            })
    }
}

fn admit_campaign(context: &PortContext, required: Permission) -> Result<(Uuid, Uuid), PortError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|tenant_id| !tenant_id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "newsletter.invalid_tenant_id",
                "Port context tenant must be a non-nil UUID",
            )
        })?;
    let denied = || {
        PortError::forbidden(
            "newsletter.campaign_permission_denied",
            "Campaign access requires an authenticated user with the required permission",
        )
    };
    let user_id = Uuid::parse_str(&context.actor.id)
        .ok()
        .filter(|id| context.actor.kind == PortActorKind::User && !id.is_nil())
        .ok_or_else(denied)?;
    if !context
        .claims
        .iter()
        .filter_map(|claim| claim.parse::<Permission>().ok())
        .any(|grant| has_effective_permission(&[grant], &required))
    {
        return Err(denied());
    }
    Ok((tenant_id, user_id))
}

fn map_newsletter_error(error: crate::NewsletterError) -> PortError {
    use rustok_api::{PortError, PortErrorKind};

    match error {
        crate::NewsletterError::NotFound(msg) => PortError {
            kind: PortErrorKind::NotFound,
            code: "newsletter.not_found".to_string(),
            message: msg,
            retryable: false,
        },
        crate::NewsletterError::Validation(msg) => PortError {
            kind: PortErrorKind::Validation,
            code: "newsletter.validation".to_string(),
            message: msg,
            retryable: false,
        },
        crate::NewsletterError::DuplicateSubscriber(email) => PortError {
            kind: PortErrorKind::Conflict,
            code: "newsletter.duplicate_subscriber".to_string(),
            message: format!("subscriber already exists: {email}"),
            retryable: false,
        },
        crate::NewsletterError::InvalidCampaignStatus { current, required } => PortError {
            kind: PortErrorKind::Conflict,
            code: "newsletter.invalid_status".to_string(),
            message: format!("campaign status {current} invalid, required {required}"),
            retryable: false,
        },
        crate::NewsletterError::Conflict(msg) => PortError {
            kind: PortErrorKind::Conflict,
            code: "newsletter.conflict".to_string(),
            message: msg,
            retryable: false,
        },
        crate::NewsletterError::Delivery(msg) => PortError {
            kind: PortErrorKind::Unavailable,
            code: "newsletter.delivery".to_string(),
            message: msg,
            retryable: true,
        },
        crate::NewsletterError::Database(err) => PortError {
            kind: PortErrorKind::Unavailable,
            code: "newsletter.database".to_string(),
            message: err.to_string(),
            retryable: true,
        },
        crate::NewsletterError::Api(err) => PortError {
            kind: PortErrorKind::InvariantViolation,
            code: "newsletter.api".to_string(),
            message: err.to_string(),
            retryable: false,
        },
    }
}

#[cfg(test)]
mod campaign_port_tests {
    use super::*;
    use rustok_api::{
        PortActor, PortErrorKind,
        module_policy::{
            ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
            ModuleEffectivePolicyReaderError, ModuleEffectivePolicySelectionSource,
            ModuleEffectivePolicyView,
        },
    };

    struct TestPolicy {
        blocked: Option<Uuid>,
        unavailable: bool,
    }

    #[async_trait]
    impl ModuleEffectivePolicyReader for TestPolicy {
        async fn resolve(
            &self,
            tenant_id: Uuid,
        ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
            if self.unavailable {
                return Err(ModuleEffectivePolicyReaderError::Unavailable);
            }
            Ok(ModuleEffectivePolicyView {
                policy_revision: "test".into(),
                decisions: vec![ModuleEffectivePolicyDecisionView {
                    module_slug: "newsletter".into(),
                    enabled: self.blocked != Some(tenant_id),
                    selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                    policy_revision: "test".into(),
                    denial_reasons: vec![],
                }],
            })
        }
    }

    fn host(db: DatabaseConnection) -> HostRuntimeContext {
        rustok_core::ModuleRegistry::new()
            .register(crate::NewsletterModule::new())
            .build_runtime_extensions()
            .unwrap()
            .apply_to_host_runtime(HostRuntimeContext::new(db))
    }

    fn test_port() -> Arc<dyn NewsletterCampaignPort> {
        campaign_port_from_host(&host(DatabaseConnection::default()).with_shared_value(
            SharedModuleEffectivePolicyReader(Arc::new(TestPolicy {
                blocked: None,
                unavailable: false,
            })),
        ))
        .unwrap()
    }

    fn context(tenant_id: impl Into<String>) -> PortContext {
        PortContext::new(
            tenant_id,
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "newsletter-test",
        )
        .with_idempotency_key(Uuid::new_v4().to_string())
    }

    #[test]
    fn campaign_tenant_is_derived_from_context() {
        let tenant_id = Uuid::new_v4();
        assert_eq!(
            admit_campaign(
                &context(tenant_id.to_string()).with_claim(Permission::NEWSLETTER_READ.to_string()),
                Permission::NEWSLETTER_READ,
            )
            .map(|(tenant, _)| tenant),
            Ok(tenant_id)
        );
    }

    #[tokio::test]
    async fn campaign_operations_reject_invalid_context_before_using_services() {
        let port = test_port();
        let campaign_id = Uuid::new_v4();
        for tenant_id in ["", "invalid-tenant", "00000000-0000-0000-0000-000000000000"] {
            let context = context(tenant_id);
            let errors = [
                port.create_campaign(context.clone(), "Draft".into(), "Subject".into(), vec![])
                    .await
                    .unwrap_err(),
                port.schedule_campaign(context.clone(), campaign_id, chrono::Utc::now())
                    .await
                    .unwrap_err(),
                port.cancel_campaign(context.clone(), campaign_id)
                    .await
                    .unwrap_err(),
                port.fetch_campaign_content(context, campaign_id)
                    .await
                    .unwrap_err(),
            ];
            for error in errors {
                assert_eq!(error.kind, PortErrorKind::Validation);
                assert_eq!(error.code, "newsletter.invalid_tenant_id");
                assert!(!error.retryable);
            }
        }
    }

    async fn operation_codes(
        port: &dyn NewsletterCampaignPort,
        context: PortContext,
    ) -> [String; 4] {
        let campaign_id = Uuid::nil();
        [
            port.create_campaign(context.clone(), "".into(), "Subject".into(), vec![])
                .await
                .unwrap_err()
                .code,
            port.schedule_campaign(context.clone(), campaign_id, chrono::Utc::now())
                .await
                .unwrap_err()
                .code,
            port.cancel_campaign(context.clone(), campaign_id)
                .await
                .unwrap_err()
                .code,
            port.fetch_campaign_content(context, campaign_id)
                .await
                .unwrap_err()
                .code,
        ]
    }

    #[tokio::test]
    async fn campaign_operations_require_matching_effective_grants() {
        const DENIED: &str = "newsletter.campaign_permission_denied";
        const INVALID: &str = "newsletter.invalid_id";
        const INVALID_DRAFT: &str = "newsletter.validation";
        let port = test_port();
        let context = context(Uuid::new_v4().to_string()).with_claim("unknown-claim");
        assert_eq!(
            operation_codes(port.as_ref(), context.clone()).await,
            [DENIED; 4]
        );

        for (permission, expected) in [
            (
                Permission::NEWSLETTER_CREATE,
                [INVALID_DRAFT, DENIED, DENIED, DENIED],
            ),
            (
                Permission::NEWSLETTER_UPDATE,
                [DENIED, INVALID, INVALID, DENIED],
            ),
            (
                Permission::NEWSLETTER_READ,
                [DENIED, DENIED, DENIED, INVALID],
            ),
            (Permission::NEWSLETTER_LIST, [DENIED; 4]),
            (
                Permission::NEWSLETTER_MANAGE,
                [INVALID_DRAFT, INVALID, INVALID, INVALID],
            ),
        ] {
            let context = context.clone().with_claim(permission.to_string());
            assert_eq!(operation_codes(port.as_ref(), context).await, expected);
        }
    }

    #[tokio::test]
    async fn campaign_operations_deny_invalid_or_non_user_actors_even_with_manage() {
        let port = test_port();
        for actor in [
            PortActor::user("invalid-user"),
            PortActor::user(Uuid::nil().to_string()),
            PortActor::service(Uuid::new_v4().to_string()),
            PortActor::system(),
        ] {
            let mut context = context(Uuid::new_v4().to_string())
                .with_claim(Permission::NEWSLETTER_MANAGE.to_string());
            context.actor = actor;
            assert_eq!(
                operation_codes(port.as_ref(), context).await,
                ["newsletter.campaign_permission_denied"; 4],
            );
        }
    }

    #[tokio::test]
    async fn host_campaign_port_requires_owner_and_policy() {
        let host_without_owner = HostRuntimeContext::new(DatabaseConnection::default())
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(TestPolicy {
                blocked: None,
                unavailable: false,
            })));
        assert!(campaign_port_from_host(&host_without_owner).is_none());
        let host_without_policy = host(DatabaseConnection::default());
        assert!(campaign_port_from_host(&host_without_policy).is_none());

        let host = host_without_policy.with_shared_value(SharedModuleEffectivePolicyReader(
            Arc::new(TestPolicy {
                blocked: None,
                unavailable: true,
            }),
        ));
        let port = campaign_port_from_host(&host).unwrap();
        let ctx = context(Uuid::new_v4().to_string())
            .with_claim(Permission::NEWSLETTER_MANAGE.to_string());
        assert_eq!(
            operation_codes(port.as_ref(), ctx).await,
            ["newsletter.policy_unavailable"; 4],
        );
    }

    struct TestContent {
        tenant: Uuid,
    }

    #[async_trait]
    impl crate::NewsletterContentProvider for TestContent {
        fn source_slug(&self) -> ContentSourceSlug {
            ContentSourceSlug::new("fixture").unwrap()
        }

        async fn fetch_content(
            &self,
            request: crate::ContentFetchRequest,
        ) -> Result<Vec<NewsletterContentItem>, crate::NewsletterApiError> {
            assert_eq!(request.tenant_id, self.tenant);
            Ok(vec![NewsletterContentItem {
                source_id: Uuid::new_v4(),
                source_slug: request.source_slug,
                title: "Fixture article".into(),
                summary: None,
                url: None,
                image_url: None,
                published_at: chrono::Utc::now(),
                locale: "en".into(),
                metadata: None,
            }])
        }

        async fn has_content(&self, tenant_id: Uuid) -> bool {
            tenant_id == self.tenant
        }
    }

    #[tokio::test]
    async fn host_campaign_port_preserves_tenant_and_fails_closed() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        init_schema(&db).await;
        let tenant = Uuid::new_v4();
        let blocked = Uuid::new_v4();
        let runtime = host(db.clone()).with_shared_value(SharedModuleEffectivePolicyReader(
            Arc::new(TestPolicy {
                blocked: Some(blocked),
                unavailable: false,
            }),
        ));
        let port = campaign_port_from_host(&runtime).unwrap();
        let operator = |tenant_id: Uuid| {
            context(tenant_id.to_string()).with_claim(Permission::NEWSLETTER_MANAGE.to_string())
        };
        assert_eq!(
            operation_codes(port.as_ref(), operator(blocked)).await,
            ["newsletter.module_disabled"; 4],
        );

        let id = port
            .create_campaign(
                operator(tenant),
                "Draft".into(),
                "Subject".into(),
                vec![ContentSourceSlug::new("fixture").unwrap()],
            )
            .await
            .unwrap();
        let foreign = port
            .cancel_campaign(operator(Uuid::new_v4()), id)
            .await
            .unwrap_err();
        assert_eq!(foreign.kind, PortErrorKind::NotFound);
        let content = port
            .fetch_campaign_content(operator(tenant), id)
            .await
            .unwrap_err();
        assert_eq!(content.code, "newsletter.content_registry_unavailable");

        let mut providers = ContentProviderRegistry::new();
        providers.register(Arc::new(TestContent { tenant }));
        let port =
            campaign_port_from_host(&runtime.with_shared_value(Arc::new(providers))).unwrap();
        let items = port
            .fetch_campaign_content(operator(tenant), id)
            .await
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Fixture article");
        let foreign_read = port
            .fetch_campaign_content(operator(Uuid::new_v4()), id)
            .await
            .unwrap_err();
        assert_eq!(foreign_read.kind, PortErrorKind::NotFound);

        port.schedule_campaign(
            operator(tenant),
            id,
            chrono::Utc::now() + chrono::Duration::hours(1),
        )
        .await
        .unwrap();
        let service = CampaignService::new(db);
        assert_eq!(
            service.get(tenant, id).await.unwrap().status,
            crate::CampaignStatus::Scheduled
        );
        port.cancel_campaign(operator(tenant), id).await.unwrap();
        assert_eq!(
            service.get(tenant, id).await.unwrap().status,
            crate::CampaignStatus::Cancelled
        );
    }

    async fn init_schema(db: &DatabaseConnection) {
        use sea_orm_migration::{MigrationTrait, SchemaManager};
        let schema = SchemaManager::new(db);
        crate::migrations::CreateNewsletterTables
            .up(&schema)
            .await
            .unwrap();
        rustok_outbox_storage::SysEventsMigration
            .up(&schema)
            .await
            .unwrap();
    }

    async fn exercise_draft_replay(db: DatabaseConnection) {
        use sea_orm::{EntityTrait, PaginatorTrait};
        init_schema(&db).await;
        let tenant = Uuid::new_v4();
        let runtime = host(db.clone()).with_shared_value(SharedModuleEffectivePolicyReader(
            Arc::new(TestPolicy {
                blocked: None,
                unavailable: false,
            }),
        ));
        let ctx = context(tenant.to_string()).with_claim(Permission::NEWSLETTER_CREATE.to_string());
        let port = campaign_port_from_host(&runtime).unwrap();

        let mut without_key = ctx.clone();
        without_key.idempotency_key = None;
        assert_eq!(
            port.create_campaign(without_key, "Draft".into(), "Subject".into(), vec![])
                .await
                .unwrap_err()
                .code,
            "port.idempotency_key_required",
        );
        let id = port
            .create_campaign(ctx.clone(), "Draft".into(), "Subject".into(), vec![])
            .await
            .unwrap();
        let second_port = campaign_port_from_host(&runtime).unwrap();
        assert_eq!(
            second_port
                .create_campaign(ctx.clone(), "Draft".into(), "Subject".into(), vec![])
                .await
                .unwrap(),
            id,
        );
        assert_eq!(
            second_port
                .create_campaign(ctx.clone(), "Different".into(), "Subject".into(), vec![])
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Conflict,
        );
        assert_eq!(
            crate::entities::campaign::Entity::find()
                .count(&db)
                .await
                .unwrap(),
            1
        );

        let mut no_grant = ctx.clone();
        no_grant.claims.clear();
        assert_eq!(
            second_port
                .create_campaign(no_grant, "Draft".into(), "Subject".into(), vec![])
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Forbidden,
        );
        let mut other_actor = ctx.clone();
        other_actor.actor = PortActor::user(Uuid::new_v4().to_string());
        assert_ne!(
            second_port
                .create_campaign(other_actor, "Draft".into(), "Subject".into(), vec![])
                .await
                .unwrap(),
            id,
        );
        let mut other_tenant = ctx;
        other_tenant.tenant_id = Uuid::new_v4().to_string();
        assert_ne!(
            second_port
                .create_campaign(other_tenant, "Draft".into(), "Subject".into(), vec![])
                .await
                .unwrap(),
            id,
        );
        assert_eq!(
            crate::entities::campaign::Entity::find()
                .count(&db)
                .await
                .unwrap(),
            3
        );
    }

    #[tokio::test]
    async fn draft_creation_replays_on_sqlite() {
        exercise_draft_replay(sea_orm::Database::connect("sqlite::memory:").await.unwrap()).await;
    }

    #[tokio::test]
    #[ignore = "requires a fresh disposable PostgreSQL database"]
    async fn draft_creation_replays_on_postgres() {
        let url = std::env::var("NEWSLETTER_TEST_DATABASE_URL")
            .expect("set NEWSLETTER_TEST_DATABASE_URL to a fresh disposable database");
        exercise_draft_replay(sea_orm::Database::connect(url).await.unwrap()).await;
    }

    #[tokio::test]
    async fn draft_insert_rolls_back_if_receipt_cannot_be_completed() {
        use sea_orm::{ConnectionTrait, EntityTrait, PaginatorTrait};
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        init_schema(&db).await;
        db.execute_unprepared(
            "CREATE TRIGGER deny_receipt_completion
             BEFORE UPDATE OF status ON owner_operation_receipts
             WHEN NEW.status = 'completed'
             BEGIN SELECT RAISE(ABORT, 'fixture forbids receipt completion'); END",
        )
        .await
        .unwrap();

        let runtime = host(db.clone()).with_shared_value(SharedModuleEffectivePolicyReader(
            Arc::new(TestPolicy {
                blocked: None,
                unavailable: false,
            }),
        ));
        let port = campaign_port_from_host(&runtime).unwrap();
        let ctx = context(Uuid::new_v4().to_string())
            .with_claim(Permission::NEWSLETTER_CREATE.to_string());
        assert!(
            port.create_campaign(ctx.clone(), "Draft".into(), "Subject".into(), vec![])
                .await
                .unwrap_err()
                .retryable
        );
        assert_eq!(
            crate::entities::campaign::Entity::find()
                .count(&db)
                .await
                .unwrap(),
            0
        );

        db.execute_unprepared("DROP TRIGGER deny_receipt_completion")
            .await
            .unwrap();
        port.create_campaign(ctx, "Draft".into(), "Subject".into(), vec![])
            .await
            .unwrap();
        assert_eq!(
            crate::entities::campaign::Entity::find()
                .count(&db)
                .await
                .unwrap(),
            1
        );
    }
}
