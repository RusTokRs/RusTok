//! Cross-boundary port definitions and implementations for the newsletter module.

use std::{future::Future, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{
    HostRuntimeContext, Permission, PortActorKind, PortContext, PortError, PortErrorKind,
    RuntimeLocale, has_effective_permission,
    module_policy::{ModuleEffectivePolicyView, SharedModuleEffectivePolicyReader},
};
use rustok_outbox_storage::idempotency::{self, Admission, OwnerOperationScope};
use sea_orm::{ActiveModelTrait, DatabaseConnection, DatabaseTransaction, TransactionTrait};
use serde::{Serialize, de::DeserializeOwned};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::dto::{CreateCampaignInput, ScheduleCampaignInput, SubscribeInput};
use crate::model::SubscriberStatus;
use crate::services::{CampaignService, SubscriberService};
use rustok_newsletter_ports::{
    ContentSourceSlug, NewsletterCampaignPort, NewsletterContentItem, NewsletterStorefrontBase,
};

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

pub(crate) fn embedded_campaign_port(
    host: &HostRuntimeContext,
) -> Option<Arc<dyn NewsletterCampaignPort>> {
    Some(Arc::new(CampaignPortImpl {
        db: host.db_clone(),
        policy: host.shared_get::<SharedModuleEffectivePolicyReader>()?,
        host: host.clone(),
    }))
}

const CAMPAIGN_BUDGET_LIMIT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
struct CampaignDeadline(Instant);

impl CampaignDeadline {
    fn from_context(context: &PortContext) -> Result<Self, PortError> {
        context.require_deadline_semantics()?;
        let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
        Ok(Self(Instant::now() + budget.min(CAMPAIGN_BUDGET_LIMIT)))
    }

    fn check(self) -> Result<(), PortError> {
        if Instant::now() >= self.0 {
            Err(campaign_timeout())
        } else {
            Ok(())
        }
    }

    async fn run<T>(
        self,
        operation: impl Future<Output = Result<T, PortError>>,
    ) -> Result<T, PortError> {
        self.check()?;
        let outcome = timeout_at(self.0, operation)
            .await
            .map_err(|_| campaign_timeout())?;
        self.check()?;
        outcome
    }
}

fn campaign_timeout() -> PortError {
    PortError::timeout(
        "newsletter.campaign_deadline_exceeded",
        "Campaign deadline exceeded; retry a write with the same key",
    )
}

struct CampaignWrite<'a> {
    caller: (Uuid, Uuid),
    key: &'a str,
    deadline: CampaignDeadline,
}

struct CampaignPortImpl {
    db: DatabaseConnection,
    policy: SharedModuleEffectivePolicyReader,
    host: HostRuntimeContext,
}

impl CampaignPortImpl {
    async fn admit(
        &self,
        context: &PortContext,
        required: Permission,
    ) -> Result<(Uuid, Uuid), PortError> {
        let (tenant_id, user_id, _) = self.admit_with_policy(context, required).await?;
        Ok((tenant_id, user_id))
    }

    async fn admit_with_policy(
        &self,
        context: &PortContext,
        required: Permission,
    ) -> Result<(Uuid, Uuid, ModuleEffectivePolicyView), PortError> {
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
        Ok((tenant_id, user_id, policy))
    }

    async fn write_once<T: Serialize + DeserializeOwned + Send>(
        &self,
        command: CampaignWrite<'_>,
        operation: &'static str,
        request: &(impl Serialize + Sync),
        apply: impl AsyncFnOnce(&DatabaseTransaction) -> Result<T, PortError> + Send,
    ) -> Result<T, PortError> {
        let (tenant_id, actor_id) = command.caller;
        command.deadline.check()?;
        const OWNER: &str = "newsletter";
        let key = idempotency::scoped_caller_idempotency_key(
            OWNER,
            tenant_id,
            actor_id,
            operation,
            None,
            command.key,
        );
        let lease = match idempotency::admit(
            &self.db,
            OwnerOperationScope::Tenant(tenant_id),
            OWNER,
            &key,
            operation,
            request,
        )
        .await?
        {
            Admission::Run(lease) => lease,
            Admission::Replay(value) => {
                return serde_json::from_value(value).map_err(|_| {
                    PortError::invariant_violation(
                        "newsletter.invalid_campaign_receipt",
                        "Campaign command receipt has an invalid result",
                    )
                });
            }
            Admission::ReplayError(error) => return Err(error),
        };

        let unknown = || {
            PortError::unavailable(
                if operation == "create_campaign" {
                    "newsletter.create_outcome_unknown"
                } else {
                    "newsletter.campaign_outcome_unknown"
                },
                "Campaign command not confirmed; retry with the same key",
            )
        };
        let tx = match self.db.begin().await {
            Ok(tx) => tx,
            Err(_) => {
                tracing::warn!("Newsletter campaign transaction could not start");
                let retryable = unknown();
                idempotency::release_retryable(&self.db, lease, &retryable).await?;
                return Err(retryable);
            }
        };
        let result = async {
            idempotency::lock_current(&tx, lease).await?;
            command.deadline.check()?;
            let result = apply(&tx).await?;
            command.deadline.check()?;
            idempotency::complete(&tx, lease, &result).await?;
            command.deadline.check()?;
            Ok::<_, PortError>(result)
        }
        .await;
        match result {
            Ok(outcome) => {
                // A failed commit response does not prove rollback. Retain the
                // fenced lease; a later retry either replays or reclaims it.
                tx.commit().await.map_err(|_| {
                    tracing::warn!("Newsletter campaign commit was not confirmed");
                    unknown()
                })?;
                Ok(outcome)
            }
            Err(error) => {
                tx.rollback().await.map_err(|_| {
                    tracing::warn!("Newsletter campaign rollback was not confirmed");
                    unknown()
                })?;
                if error.retryable {
                    idempotency::release_retryable(&self.db, lease, &error).await?;
                } else if matches!(
                    error.kind,
                    PortErrorKind::Validation | PortErrorKind::NotFound | PortErrorKind::Conflict
                ) {
                    idempotency::fail(&self.db, lease, &error).await?;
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
        let deadline = CampaignDeadline::from_context(&context)?;
        deadline
            .run(async {
                let caller = self.admit(&context, Permission::NEWSLETTER_CREATE).await?;
                let key = campaign_write_key(&context)?;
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
                let draft = CampaignService::prepare_draft(caller.0, input.clone())
                    .map_err(map_newsletter_error)?;
                let created: Uuid = self
                    .write_once(
                        CampaignWrite {
                            caller,
                            key,
                            deadline,
                        },
                        "create_campaign",
                        &input,
                        async move |tx| {
                            draft
                                .insert(tx)
                                .await
                                .map(|created| created.id)
                                .map_err(|_| {
                                    tracing::warn!("Newsletter draft insert failed");
                                    PortError::unavailable(
                                        "newsletter.create_outcome_unknown",
                                        "Campaign creation not confirmed; retry with the same key",
                                    )
                                })
                        },
                    )
                    .await?;
                if created.is_nil() {
                    return Err(PortError::invariant_violation(
                        "newsletter.invalid_create_receipt",
                        "Campaign creation receipt has a nil ID",
                    ));
                }
                Ok(created)
            })
            .await
    }

    async fn schedule_campaign(
        &self,
        context: PortContext,
        campaign_id: Uuid,
        scheduled_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), PortError> {
        let deadline = CampaignDeadline::from_context(&context)?;
        deadline
            .run(async {
                let caller = self.admit(&context, Permission::NEWSLETTER_UPDATE).await?;
                if campaign_id.is_nil() {
                    return Err(PortError::validation(
                        "newsletter.invalid_id",
                        "Campaign ID must not be nil",
                    ));
                }
                let key = campaign_write_key(&context)?;
                let request = (campaign_id, scheduled_at);
                let service = CampaignService::new(self.db.clone());
                self.write_once(
                    CampaignWrite {
                        caller,
                        key,
                        deadline,
                    },
                    "schedule_campaign",
                    &request,
                    async move |tx| {
                        service
                            .schedule_in(
                                tx,
                                caller.0,
                                campaign_id,
                                ScheduleCampaignInput { scheduled_at },
                            )
                            .await
                            .map(|_| ())
                            .map_err(map_campaign_command_error)
                    },
                )
                .await
            })
            .await
    }

    async fn cancel_campaign(
        &self,
        context: PortContext,
        campaign_id: Uuid,
    ) -> Result<(), PortError> {
        let deadline = CampaignDeadline::from_context(&context)?;
        deadline
            .run(async {
                let caller = self.admit(&context, Permission::NEWSLETTER_UPDATE).await?;
                if campaign_id.is_nil() {
                    return Err(PortError::validation(
                        "newsletter.invalid_id",
                        "Campaign ID must not be nil",
                    ));
                }
                let key = campaign_write_key(&context)?;
                let service = CampaignService::new(self.db.clone());
                self.write_once(
                    CampaignWrite {
                        caller,
                        key,
                        deadline,
                    },
                    "cancel_campaign",
                    &campaign_id,
                    async move |tx| {
                        service
                            .cancel_in(tx, caller.0, campaign_id)
                            .await
                            .map(|_| ())
                            .map_err(map_campaign_command_error)
                    },
                )
                .await
            })
            .await
    }

    async fn fetch_campaign_content(
        &self,
        context: PortContext,
        campaign_id: Uuid,
        storefront: Option<&NewsletterStorefrontBase>,
    ) -> Result<Vec<NewsletterContentItem>, PortError> {
        let deadline = CampaignDeadline::from_context(&context)?;
        deadline
            .run(async {
                let (tenant_id, _, policy) = self
                    .admit_with_policy(&context, Permission::NEWSLETTER_READ)
                    .await?;
                if campaign_id.is_nil() {
                    return Err(PortError::validation(
                        "newsletter.invalid_id",
                        "Campaign ID must not be nil",
                    ));
                }
                let locale = RuntimeLocale::new(&context.locale).map_err(|_| {
                    PortError::validation(
                        "newsletter.invalid_content_locale",
                        "Campaign content requires a valid request locale",
                    )
                })?;
                let service = CampaignService::new(self.db.clone());
                let campaign = service
                    .get(tenant_id, campaign_id)
                    .await
                    .map_err(map_newsletter_error)?;

                let slugs = CampaignService::parse_content_sources(&campaign.content_sources)
                    .map_err(|_| PortError::invariant_violation(
                        "newsletter.invalid_campaign_content_sources",
                        "The campaign's saved sources are invalid; edit the campaign before previewing it",
                    ))?;

                crate::provider::fetch_for_sources(
                    &self.host, &policy, tenant_id, &slugs, &locale, storefront,
                )
                .await
            })
            .await
    }
}

fn campaign_write_key(context: &PortContext) -> Result<&str, PortError> {
    let key = context
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .ok_or_else(|| {
            PortError::validation(
                "port.idempotency_key_required",
                "Campaign writes require a non-empty idempotency key",
            )
        })?;
    if key.len() > 191 {
        return Err(PortError::validation(
            "newsletter.invalid_idempotency_key",
            "Campaign idempotency key exceeds 191 bytes",
        ));
    }
    Ok(key)
}

fn map_campaign_command_error(error: crate::NewsletterError) -> PortError {
    match error {
        crate::NewsletterError::Database(_) => {
            PortError::unavailable("newsletter.database", "Campaign storage is unavailable")
        }
        other => map_newsletter_error(other),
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
    use rustok_newsletter_ports::{
        ContentFetchRequest, NewsletterApiError, NewsletterContentProvider,
        embedded::{NewsletterContentSources, campaign_port_from_host},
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
        .with_deadline(CAMPAIGN_BUDGET_LIMIT)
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
                port.fetch_campaign_content(context, campaign_id, None)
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
            port.fetch_campaign_content(context, campaign_id, None)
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

    struct FixturePolicy {
        newsletter_blocked: Uuid,
        source_tenant: Uuid,
        source_enabled: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait]
    impl ModuleEffectivePolicyReader for FixturePolicy {
        async fn resolve(
            &self,
            tenant_id: Uuid,
        ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
            let mut policy = TestPolicy {
                blocked: Some(self.newsletter_blocked),
                unavailable: false,
            }
            .resolve(tenant_id)
            .await?;
            policy.decisions.push(ModuleEffectivePolicyDecisionView {
                module_slug: "external-classifieds".into(),
                enabled: tenant_id == self.source_tenant
                    && self
                        .source_enabled
                        .load(std::sync::atomic::Ordering::Relaxed),
                selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                policy_revision: "test".into(),
                denial_reasons: vec![],
            });
            Ok(policy)
        }
    }

    // Like any native extension, this module uses only platform registration
    // plus the Newsletter ports package to contribute its content provider.
    struct FixtureModule(&'static str);

    impl rustok_core::MigrationSource for FixtureModule {
        fn migrations(&self) -> Vec<Box<dyn rustok_core::MigrationTrait>> {
            vec![]
        }
    }

    impl rustok_core::RusToKModule for FixtureModule {
        fn slug(&self) -> &'static str {
            self.0
        }
        fn name(&self) -> &'static str {
            "Classifieds fixture"
        }
        fn description(&self) -> &'static str {
            "Native content source for contract tests"
        }
        fn version(&self) -> &'static str {
            "0.0.0"
        }

        fn register_runtime_extensions(
            &self,
            extensions: &mut rustok_core::ModuleRuntimeExtensions,
        ) -> rustok_core::Result<()> {
            NewsletterContentSources::register(
                extensions,
                ContentSourceSlug::new("fixture").unwrap(),
                |host| {
                    let fixture = host.shared_get::<FixtureState>()?;
                    fixture
                        .initializations
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    Some(Arc::new(TestContent {
                        tenant: fixture.tenant,
                    }))
                },
            )
        }
    }

    #[derive(Clone)]
    struct FixtureState {
        tenant: Uuid,
        initializations: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[test]
    fn native_newsletter_sources_reject_duplicate_slugs_and_outside_registration() {
        let result = rustok_core::ModuleRegistry::new()
            .register(FixtureModule("external-classifieds"))
            .register(FixtureModule("other-classifieds"))
            .build_runtime_extensions();
        let error = result
            .err()
            .expect("duplicate slug must fail registration")
            .to_string();
        assert!(error.contains("Newsletter content source `fixture` already registered by"));

        let mut extensions = rustok_core::ModuleRuntimeExtensions::default();
        assert!(
            NewsletterContentSources::register(
                &mut extensions,
                ContentSourceSlug::new("fixture").unwrap(),
                |_| None,
            )
            .is_err()
        );
    }

    struct TestContent {
        tenant: Uuid,
    }

    #[async_trait]
    impl NewsletterContentProvider for TestContent {
        fn source_slug(&self) -> ContentSourceSlug {
            ContentSourceSlug::new("fixture").unwrap()
        }

        async fn fetch_content(
            &self,
            request: ContentFetchRequest,
        ) -> Result<Vec<NewsletterContentItem>, NewsletterApiError> {
            assert_eq!(request.tenant_id, self.tenant);
            let item = NewsletterContentItem {
                source_id: Uuid::new_v4(),
                source_slug: request.source_slug,
                title: "Fixture article".into(),
                summary: None,
                url: None,
                storefront_route: Some(
                    rustok_newsletter_ports::NewsletterStorefrontRoute::new(
                        "/fixture?slug=article",
                    )
                    .unwrap(),
                ),
                image_url: None,
                published_at: chrono::Utc::now(),
                locale: request.locale.expect("campaign preview supplies a locale"),
                metadata: None,
            };
            let absolute_only = NewsletterContentItem {
                source_id: Uuid::new_v4(),
                title: "Provider-hosted article".into(),
                url: Some("https://provider.example.test/article".into()),
                storefront_route: None,
                published_at: item.published_at - chrono::Duration::hours(1),
                ..item.clone()
            };
            Ok(vec![item, absolute_only])
        }

        async fn has_content(&self, tenant_id: Uuid) -> bool {
            tenant_id == self.tenant
        }
    }

    #[tokio::test]
    async fn host_campaign_port_preserves_tenant_and_fails_closed() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        assert_native_content_host(db).await;
    }

    #[tokio::test]
    #[ignore = "requires a fresh disposable NEWSLETTER_TEST_DATABASE_URL"]
    async fn native_content_host_on_postgres() {
        let url = std::env::var("NEWSLETTER_TEST_DATABASE_URL")
            .expect("set NEWSLETTER_TEST_DATABASE_URL to a fresh disposable database");
        let db = sea_orm::Database::connect(url).await.unwrap();
        assert_native_content_host(db).await;
    }

    async fn assert_native_content_host(db: DatabaseConnection) {
        init_schema(&db).await;
        let tenant = Uuid::new_v4();
        let blocked = Uuid::new_v4();
        let source_enabled = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let runtime = host(db.clone()).with_shared_value(SharedModuleEffectivePolicyReader(
            Arc::new(FixturePolicy {
                newsletter_blocked: blocked,
                source_tenant: tenant,
                source_enabled: source_enabled.clone(),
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

        let draft_context = operator(tenant);
        let fixture_slug = ContentSourceSlug::new("fixture").unwrap();
        let duplicate = port
            .create_campaign(
                draft_context.clone(),
                "Draft".into(),
                "Subject".into(),
                vec![fixture_slug.clone(), fixture_slug.clone()],
            )
            .await
            .unwrap_err();
        assert_eq!(duplicate.kind, PortErrorKind::Validation);

        let id = port
            .create_campaign(
                draft_context,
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
            .fetch_campaign_content(operator(tenant), id, None)
            .await
            .unwrap_err();
        assert_eq!(content.code, "newsletter.content_source_unavailable");
        let empty = port
            .create_campaign(operator(tenant), "Empty".into(), "Subject".into(), vec![])
            .await
            .unwrap();
        assert!(
            port.fetch_campaign_content(operator(tenant), empty, None)
                .await
                .unwrap()
                .is_empty()
        );

        let initializations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let runtime = rustok_core::ModuleRegistry::new()
            .register(crate::NewsletterModule::new())
            .register(FixtureModule("external-classifieds"))
            .build_runtime_extensions()
            .unwrap()
            .apply_to_host_runtime(runtime);
        let unready = campaign_port_from_host(&runtime)
            .unwrap()
            .fetch_campaign_content(operator(tenant), id, None)
            .await
            .unwrap_err();
        assert_eq!(unready.code, "newsletter.content_source_unavailable");

        let runtime = runtime.with_shared_value(FixtureState {
            tenant,
            initializations: initializations.clone(),
        });
        let port = campaign_port_from_host(&runtime).unwrap();

        {
            use crate::{dto::UpdateCampaignInput, entities::campaign};
            use sea_orm::{ActiveModelTrait, EntityTrait, Set};
            // Reproduce older invalid data without passing the now-guarded writer.
            let row = campaign::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            let mut row: campaign::ActiveModel = row.into();
            row.content_sources = Set(serde_json::json!(["fixture", "fixture"]));
            row.update(&db).await.unwrap();
            let invalid = port
                .fetch_campaign_content(operator(tenant), id, None)
                .await
                .unwrap_err();
            assert_eq!(invalid.code, "newsletter.invalid_campaign_content_sources");
            assert_eq!(
                initializations.load(std::sync::atomic::Ordering::Relaxed),
                0
            );
            let rejected_context = operator(tenant);
            let scheduled_at = chrono::Utc::now() + chrono::Duration::hours(1);
            let rejection = port
                .schedule_campaign(rejected_context.clone(), id, scheduled_at)
                .await
                .unwrap_err();
            assert_eq!(rejection.kind, PortErrorKind::Validation);
            assert_eq!(rejection.code, "newsletter.validation");
            let unchanged = CampaignService::new(db.clone())
                .get(tenant, id)
                .await
                .unwrap();
            assert_eq!(unchanged.status, crate::CampaignStatus::Draft);
            assert_eq!(unchanged.scheduled_at, None);
            let repaired = CampaignService::new(db.clone())
                .update(
                    tenant,
                    id,
                    UpdateCampaignInput {
                        title: None,
                        subject: None,
                        preheader: None,
                        content_sources: Some(vec!["fixture".into()]),
                        segment_id: None,
                    },
                )
                .await
                .unwrap();
            assert_eq!(repaired.content_sources, ["fixture"]);
            let replay = port
                .schedule_campaign(rejected_context, id, scheduled_at)
                .await
                .unwrap_err();
            assert_eq!(replay.code, rejection.code);
            assert_eq!(replay.message, rejection.message);
        }

        let disabled_source_tenant = Uuid::new_v4();
        let disabled_campaign = port
            .create_campaign(
                operator(disabled_source_tenant),
                "Disabled source".into(),
                "Subject".into(),
                vec![ContentSourceSlug::new("fixture").unwrap()],
            )
            .await
            .unwrap();
        let disabled = port
            .fetch_campaign_content(operator(disabled_source_tenant), disabled_campaign, None)
            .await
            .unwrap_err();
        assert_eq!(disabled.code, "newsletter.content_source_disabled");

        let missing = port
            .create_campaign(
                operator(tenant),
                "Missing source".into(),
                "Subject".into(),
                vec![
                    ContentSourceSlug::new("fixture").unwrap(),
                    ContentSourceSlug::new("missing").unwrap(),
                ],
            )
            .await
            .unwrap();
        let missing = port
            .fetch_campaign_content(operator(tenant), missing, None)
            .await
            .unwrap_err();
        assert_eq!(missing.code, "newsletter.content_source_unavailable");
        assert_eq!(
            initializations.load(std::sync::atomic::Ordering::Relaxed),
            0
        );

        for invalid_locale in ["", "und", "invalid locale!"] {
            let mut caller = operator(tenant);
            caller.locale = invalid_locale.into();
            let error = port
                .fetch_campaign_content(caller, id, None)
                .await
                .unwrap_err();
            assert_eq!(error.kind, PortErrorKind::Validation);
            assert_eq!(error.code, "newsletter.invalid_content_locale");
        }
        assert_eq!(
            initializations.load(std::sync::atomic::Ordering::Relaxed),
            0,
        );

        let mut caller = operator(tenant);
        caller.locale = "FR-ca-u-nu-latn".into();
        let items = port.fetch_campaign_content(caller, id, None).await.unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Fixture article");
        assert_eq!(items[0].locale, "fr-CA");
        assert_eq!(
            items[0].storefront_route.as_ref().unwrap().as_str(),
            "/fixture?slug=article"
        );
        assert!(items[0].url.is_none());
        assert_eq!(
            items[1].url.as_deref(),
            Some("https://provider.example.test/article")
        );
        for (base, expected) in [
            (
                "https://preview.example.test",
                "https://preview.example.test/fixture?slug=article",
            ),
            (
                "https://another.example.test/store/fr/",
                "https://another.example.test/store/fr/fixture?slug=article",
            ),
        ] {
            let storefront = NewsletterStorefrontBase::new(base).unwrap();
            let linked = port
                .fetch_campaign_content(operator(tenant), id, Some(&storefront))
                .await
                .unwrap();
            assert_eq!(linked[0].url.as_deref(), Some(expected));
            assert_eq!(linked[0].storefront_route, items[0].storefront_route);
            assert_eq!(linked[1].url, items[1].url);
        }
        source_enabled.store(false, std::sync::atomic::Ordering::Relaxed);
        let revoked = port
            .fetch_campaign_content(operator(tenant), id, None)
            .await
            .unwrap_err();
        assert_eq!(revoked.code, "newsletter.content_source_disabled");
        let storefront = NewsletterStorefrontBase::new("https://preview.example.test").unwrap();
        let foreign_read = port
            .fetch_campaign_content(operator(Uuid::new_v4()), id, Some(&storefront))
            .await
            .unwrap_err();
        assert_eq!(foreign_read.kind, PortErrorKind::NotFound);
        assert_eq!(
            initializations.load(std::sync::atomic::Ordering::Relaxed),
            3
        );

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

    async fn exercise_transition_replay(db: DatabaseConnection) {
        init_schema(&db).await;
        let tenant = Uuid::new_v4();
        let runtime = host(db.clone()).with_shared_value(SharedModuleEffectivePolicyReader(
            Arc::new(TestPolicy {
                blocked: None,
                unavailable: false,
            }),
        ));
        let ctx = context(tenant.to_string()).with_claim(Permission::NEWSLETTER_MANAGE.to_string());
        let port = campaign_port_from_host(&runtime).unwrap();
        let id = port
            .create_campaign(ctx.clone(), "Draft".into(), "Subject".into(), vec![])
            .await
            .unwrap();
        let other = port
            .create_campaign(
                ctx.clone().with_idempotency_key("another-draft"),
                "Another".into(),
                "Subject".into(),
                vec![],
            )
            .await
            .unwrap();

        let mut no_key = ctx.clone();
        no_key.idempotency_key = None;
        let time = chrono::Utc::now() + chrono::Duration::hours(1);
        assert_eq!(
            port.schedule_campaign(no_key.clone(), id, time)
                .await
                .unwrap_err()
                .code,
            "port.idempotency_key_required"
        );
        assert_eq!(
            port.cancel_campaign(no_key, id).await.unwrap_err().code,
            "port.idempotency_key_required"
        );

        port.schedule_campaign(ctx.clone(), id, time).await.unwrap();
        let recovered = campaign_port_from_host(&runtime).unwrap();
        recovered
            .schedule_campaign(ctx.clone(), id, time)
            .await
            .unwrap();
        assert_eq!(
            recovered
                .schedule_campaign(ctx.clone(), id, time + chrono::Duration::hours(1))
                .await
                .unwrap_err()
                .code,
            "outbox.operation_receipt_conflict"
        );
        assert_eq!(
            recovered
                .schedule_campaign(ctx.clone(), other, time)
                .await
                .unwrap_err()
                .code,
            "outbox.operation_receipt_conflict"
        );

        recovered.cancel_campaign(ctx.clone(), id).await.unwrap();
        let service = CampaignService::new(db);
        let cancelled = service.get(tenant, id).await.unwrap();
        recovered.cancel_campaign(ctx.clone(), id).await.unwrap();
        recovered
            .schedule_campaign(ctx.clone(), id, time)
            .await
            .unwrap();
        let after = service.get(tenant, id).await.unwrap();
        assert_eq!(after.status, crate::CampaignStatus::Cancelled);
        assert_eq!(after.updated_at, cancelled.updated_at);
        assert_eq!(
            service.get(tenant, other).await.unwrap().status,
            crate::CampaignStatus::Draft
        );
        assert_eq!(
            recovered
                .cancel_campaign(ctx.clone(), other)
                .await
                .unwrap_err()
                .code,
            "outbox.operation_receipt_conflict"
        );

        let mut denied = ctx;
        denied.claims.clear();
        assert_eq!(
            recovered
                .cancel_campaign(denied, id)
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Forbidden
        );
    }

    #[tokio::test]
    async fn campaign_transitions_replay_on_sqlite() {
        exercise_transition_replay(sea_orm::Database::connect("sqlite::memory:").await.unwrap())
            .await;
    }

    #[tokio::test]
    #[ignore = "requires a fresh disposable PostgreSQL database"]
    async fn campaign_transitions_replay_on_postgres() {
        let url = std::env::var("NEWSLETTER_TEST_DATABASE_URL")
            .expect("set NEWSLETTER_TEST_DATABASE_URL to a fresh disposable database");
        exercise_transition_replay(sea_orm::Database::connect(url).await.unwrap()).await;
    }

    #[tokio::test]
    async fn campaign_transitions_roll_back_when_receipt_completion_fails() {
        use sea_orm::ConnectionTrait;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        init_schema(&db).await;
        let tenant = Uuid::new_v4();
        let runtime = host(db.clone()).with_shared_value(SharedModuleEffectivePolicyReader(
            Arc::new(TestPolicy {
                blocked: None,
                unavailable: false,
            }),
        ));
        let ctx = context(tenant.to_string()).with_claim(Permission::NEWSLETTER_MANAGE.to_string());
        let port = campaign_port_from_host(&runtime).unwrap();
        let id = port
            .create_campaign(ctx.clone(), "Draft".into(), "Subject".into(), vec![])
            .await
            .unwrap();
        let service = CampaignService::new(db.clone());
        let time = chrono::Utc::now() + chrono::Duration::hours(1);

        for (before, after) in [
            (
                crate::CampaignStatus::Draft,
                crate::CampaignStatus::Scheduled,
            ),
            (
                crate::CampaignStatus::Scheduled,
                crate::CampaignStatus::Cancelled,
            ),
        ] {
            db.execute_unprepared(
                "CREATE TRIGGER deny_transition_completion BEFORE UPDATE OF status ON owner_operation_receipts
                 WHEN NEW.status = 'completed'
                 BEGIN SELECT RAISE(ABORT, 'fixture forbids receipt completion'); END",
            ).await.unwrap();
            let apply = || async {
                if after == crate::CampaignStatus::Scheduled {
                    port.schedule_campaign(ctx.clone(), id, time).await
                } else {
                    port.cancel_campaign(ctx.clone(), id).await
                }
            };
            assert!(apply().await.unwrap_err().retryable);
            assert_eq!(service.get(tenant, id).await.unwrap().status, before);
            db.execute_unprepared("DROP TRIGGER deny_transition_completion")
                .await
                .unwrap();
            apply().await.unwrap();
            assert_eq!(service.get(tenant, id).await.unwrap().status, after);
        }
    }

    struct PendingPolicy;

    #[async_trait]
    impl ModuleEffectivePolicyReader for PendingPolicy {
        async fn resolve(
            &self,
            _tenant_id: Uuid,
        ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn every_campaign_call_requires_and_honors_its_budget() {
        let runtime = host(DatabaseConnection::default())
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(PendingPolicy)));
        let port = campaign_port_from_host(&runtime).unwrap();
        let ctx = context(Uuid::new_v4().to_string())
            .with_claim(Permission::NEWSLETTER_MANAGE.to_string());
        for value in [None, Some(0)] {
            let mut missing = ctx.clone();
            missing.deadline_ms = value;
            assert_eq!(
                operation_codes(port.as_ref(), missing).await,
                ["port.deadline_required"; 4],
            );
        }
        let budget = Duration::from_millis(5);
        assert_eq!(
            operation_codes(port.as_ref(), ctx.clone().with_deadline(budget)).await,
            ["newsletter.campaign_deadline_exceeded"; 4],
        );
        let oversized = ctx.with_deadline(Duration::from_millis(u64::MAX));
        let before = Instant::now();
        let deadline = CampaignDeadline::from_context(&oversized).unwrap().0;
        assert!(deadline >= before + CAMPAIGN_BUDGET_LIMIT);
        assert!(deadline <= Instant::now() + CAMPAIGN_BUDGET_LIMIT);
    }

    #[tokio::test]
    async fn deadline_cancels_an_uncommitted_campaign_write() {
        use sea_orm::{EntityTrait, PaginatorTrait};
        use std::sync::atomic::{AtomicBool, Ordering};

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        init_schema(&db).await;
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let port = CampaignPortImpl {
            db: db.clone(),
            policy: SharedModuleEffectivePolicyReader(Arc::new(PendingPolicy)),
            host: HostRuntimeContext::new(db.clone()),
        };
        let input = CreateCampaignInput {
            title: "Draft".into(),
            subject: "Subject".into(),
            preheader: None,
            content_sources: vec![],
            segment_id: None,
        };
        let draft = CampaignService::prepare_draft(tenant, input.clone()).unwrap();
        let reached_insert = &AtomicBool::new(false);
        let deadline = CampaignDeadline(Instant::now() + Duration::from_secs(1));
        let result = deadline
            .run(port.write_once(
                CampaignWrite {
                    caller: (tenant, actor),
                    key: "interrupted-draft",
                    deadline,
                },
                "create_campaign",
                &input,
                async move |tx| {
                    draft.insert(tx).await.unwrap();
                    reached_insert.store(true, Ordering::SeqCst);
                    std::future::pending::<Result<Uuid, PortError>>().await
                },
            ))
            .await;
        assert!(reached_insert.load(Ordering::SeqCst));
        let error = result.unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Timeout);
        assert!(error.retryable);
        assert_eq!(
            crate::entities::campaign::Entity::find()
                .count(&db)
                .await
                .unwrap(),
            0
        );
    }
}
