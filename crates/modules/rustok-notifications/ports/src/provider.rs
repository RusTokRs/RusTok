use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::keys::{NotificationAudienceCursor, NotificationSourceSlug, NotificationTypeKey};
use crate::model::{
    MAX_NOTIFICATION_AUDIENCE_PAGE_SIZE, NotificationAudiencePage, NotificationOpenAuthorization,
    NotificationSemanticDescriptor, NotificationSourceEventRef, NotificationTargetRef,
};

pub type NotificationProviderResult<T> = Result<T, NotificationProviderError>;

#[derive(Debug, Error, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum NotificationProviderError {
    #[error("notification source capability is unavailable")]
    CapabilityUnavailable { retryable: bool },
    #[error("notification source event is invalid")]
    InvalidEvent,
    #[error("notification source provider rejected the request")]
    Rejected,
    #[error("notification source provider failed")]
    Internal { retryable: bool },
}

impl NotificationProviderError {
    pub const fn is_retryable(self) -> bool {
        match self {
            Self::CapabilityUnavailable { retryable } | Self::Internal { retryable } => retryable,
            Self::InvalidEvent | Self::Rejected => false,
        }
    }
}

impl From<crate::model::NotificationContractError> for NotificationProviderError {
    fn from(_: crate::model::NotificationContractError) -> Self {
        Self::InvalidEvent
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DescribeNotificationRequest {
    pub event: NotificationSourceEventRef,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResolveNotificationAudienceRequest {
    pub event: NotificationSourceEventRef,
    pub descriptor: NotificationSemanticDescriptor,
    pub cursor: Option<NotificationAudienceCursor>,
    pub limit: u16,
}

impl ResolveNotificationAudienceRequest {
    pub fn bounded_limit(&self) -> usize {
        usize::from(self.limit).min(MAX_NOTIFICATION_AUDIENCE_PAGE_SIZE)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AuthorizeNotificationTargetRequest {
    pub tenant_id: Uuid,
    pub recipient_id: Uuid,
    pub target: NotificationTargetRef,
}

impl AuthorizeNotificationTargetRequest {
    pub fn validate(&self) -> Result<(), crate::model::NotificationContractError> {
        if self.tenant_id.is_nil() {
            return Err(crate::model::NotificationContractError::NilTenantId);
        }
        if self.recipient_id.is_nil() {
            return Err(crate::model::NotificationContractError::NilRecipientId);
        }
        self.target.validate()?;
        Ok(())
    }
}

/// Exact queued candidate identity, separate from opening an already-created
/// notification. Notification type need not be the underlying journal type.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AuthorizeNotificationCandidateRequest {
    pub tenant_id: Uuid,
    pub recipient_id: Uuid,
    pub source_event_id: Uuid,
    pub source_revision: u64,
    pub descriptor: NotificationSemanticDescriptor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationSourceRegistryEntry {
    pub slug: NotificationSourceSlug,
    pub display_name: String,
    pub supported_types: Vec<NotificationTypeKey>,
}

#[async_trait]
pub trait NotificationSourceProvider: Send + Sync {
    fn slug(&self) -> NotificationSourceSlug;

    fn display_name(&self) -> &'static str;

    fn supported_types(&self) -> Vec<NotificationTypeKey>;

    async fn describe_event(
        &self,
        request: DescribeNotificationRequest,
    ) -> NotificationProviderResult<Option<NotificationSemanticDescriptor>>;

    async fn resolve_audience(
        &self,
        request: ResolveNotificationAudienceRequest,
    ) -> NotificationProviderResult<NotificationAudiencePage>;

    async fn authorize_target_open(
        &self,
        request: AuthorizeNotificationTargetRequest,
    ) -> NotificationProviderResult<NotificationOpenAuthorization>;

    /// Source-owned final admission before creating an in-app notification.
    /// Existing providers retain target-open authorization as the default.
    async fn authorize_candidate(
        &self,
        request: AuthorizeNotificationCandidateRequest,
    ) -> NotificationProviderResult<bool> {
        if request.source_event_id.is_nil() || request.source_revision == 0 {
            return Err(NotificationProviderError::InvalidEvent);
        }
        let target = AuthorizeNotificationTargetRequest {
            tenant_id: request.tenant_id,
            recipient_id: request.recipient_id,
            target: request.descriptor.target,
        };
        target.validate()?;
        Ok(self.authorize_target_open(target).await? != NotificationOpenAuthorization::Unavailable)
    }

    /// Returns the persisted occurrence time in Unix microseconds for an exact
    /// mention that still exists and is visible to the specified recipient.
    async fn visible_mention_occurred_at(
        &self,
        _event: NotificationSourceEventRef,
        _recipient_id: Uuid,
    ) -> NotificationProviderResult<Option<i64>> {
        Ok(None)
    }
}
