//! Notifications-owned portable semantic source and reconciliation contracts.
//! No native owner, registry, runtime context or persistence dependency.

mod keys;
mod model;
mod provider;
mod reconciliation;

pub use keys::{
    NotificationAudienceCursor, NotificationKeyError, NotificationSourceSlug,
    NotificationTargetKind, NotificationTargetRoute, NotificationTemplateKey, NotificationTypeKey,
};
pub use model::{
    MAX_NOTIFICATION_AUDIENCE_PAGE_SIZE, MAX_NOTIFICATION_TEMPLATE_DATA_BYTES,
    MAX_NOTIFICATION_TEMPLATE_FIELDS, MAX_NOTIFICATION_TEMPLATE_KEY_BYTES,
    MAX_NOTIFICATION_TEMPLATE_VALUE_BYTES, NotificationAudienceCandidate, NotificationAudiencePage,
    NotificationContractError, NotificationOpenAuthorization, NotificationPriority,
    NotificationSemanticDescriptor, NotificationSourceEventRef, NotificationTargetRef,
    NotificationTemplateData,
};
pub use provider::{
    AuthorizeNotificationCandidateRequest, AuthorizeNotificationTargetRequest,
    DescribeNotificationRequest, NotificationProviderError, NotificationProviderResult,
    NotificationSourceProvider, NotificationSourceRegistryEntry,
    ResolveNotificationAudienceRequest,
};
pub use reconciliation::{
    NotificationInboxReconciliationInspectPage, NotificationInboxReconciliationInspectPort,
    NotificationInboxReconciliationInspectRequest,
};
