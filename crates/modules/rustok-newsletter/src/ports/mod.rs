//! Cross-boundary port definitions and implementations for the newsletter module.

use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{Permission, PortActorKind, PortContext, PortError, has_effective_permission};
use sea_orm::DatabaseConnection;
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
    /// Create a new draft campaign.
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

/// Port implementation for campaign operations.
pub struct CampaignPortImpl {
    db: DatabaseConnection,
    content_registry: Option<Arc<ContentProviderRegistry>>,
}

impl CampaignPortImpl {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            content_registry: None,
        }
    }

    pub fn with_content_registry(
        db: DatabaseConnection,
        content_registry: Arc<ContentProviderRegistry>,
    ) -> Self {
        Self {
            db,
            content_registry: Some(content_registry),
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
        let tenant_id = admit_campaign(&context, Permission::NEWSLETTER_CREATE)?;
        let service = CampaignService::new(self.db.clone());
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
        let response = service
            .create(tenant_id, input)
            .await
            .map_err(map_newsletter_error)?;
        Ok(response.id)
    }

    async fn schedule_campaign(
        &self,
        context: PortContext,
        campaign_id: Uuid,
        scheduled_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), PortError> {
        let tenant_id = admit_campaign(&context, Permission::NEWSLETTER_UPDATE)?;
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
        let tenant_id = admit_campaign(&context, Permission::NEWSLETTER_UPDATE)?;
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
        let tenant_id = admit_campaign(&context, Permission::NEWSLETTER_READ)?;
        if campaign_id.is_nil() {
            return Err(PortError::validation(
                "newsletter.invalid_id",
                "Campaign ID must not be nil",
            ));
        }
        let Some(registry) = &self.content_registry else {
            return Ok(Vec::new());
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

fn admit_campaign(context: &PortContext, required: Permission) -> Result<Uuid, PortError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|tenant_id| !tenant_id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "newsletter.invalid_tenant_id",
                "Port context tenant must be a non-nil UUID",
            )
        })?;
    let valid_user = context.actor.kind == PortActorKind::User
        && Uuid::parse_str(&context.actor.id).is_ok_and(|id| !id.is_nil());
    let granted = valid_user
        && context
            .claims
            .iter()
            .filter_map(|claim| claim.parse::<Permission>().ok())
            .any(|grant| has_effective_permission(&[grant], &required));

    if !granted {
        return Err(PortError::forbidden(
            "newsletter.campaign_permission_denied",
            "Campaign access requires an authenticated user with the required permission",
        ));
    }
    Ok(tenant_id)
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
    use rustok_api::{PortActor, PortErrorKind};

    fn context(tenant_id: impl Into<String>) -> PortContext {
        PortContext::new(
            tenant_id,
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "newsletter-test",
        )
    }

    #[test]
    fn campaign_tenant_is_derived_from_context() {
        let tenant_id = Uuid::new_v4();
        assert_eq!(
            admit_campaign(
                &context(tenant_id.to_string()).with_claim(Permission::NEWSLETTER_READ.to_string()),
                Permission::NEWSLETTER_READ,
            ),
            Ok(tenant_id)
        );
    }

    #[tokio::test]
    async fn campaign_operations_reject_invalid_context_before_using_services() {
        let port = CampaignPortImpl::new(DatabaseConnection::default());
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

    async fn operation_codes(port: &CampaignPortImpl, context: PortContext) -> [String; 4] {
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
        let port = CampaignPortImpl::new(DatabaseConnection::default());
        let context = context(Uuid::new_v4().to_string()).with_claim("unknown-claim");
        assert_eq!(operation_codes(&port, context.clone()).await, [DENIED; 4]);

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
            assert_eq!(operation_codes(&port, context).await, expected);
        }
    }

    #[tokio::test]
    async fn campaign_operations_deny_invalid_or_non_user_actors_even_with_manage() {
        let port = CampaignPortImpl::new(DatabaseConnection::default());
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
                operation_codes(&port, context).await,
                ["newsletter.campaign_permission_denied"; 4],
            );
        }
    }
}
