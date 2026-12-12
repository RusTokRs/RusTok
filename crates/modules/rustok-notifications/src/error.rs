use crate::NotificationProviderError;
use thiserror::Error;

pub type NotificationResult<T> = Result<T, NotificationError>;

#[derive(Debug, Error)]
pub enum NotificationError {
    #[error("notification source is not registered")]
    SourceUnavailable,
    #[error("notification source does not support this event type")]
    UnsupportedEvent,
    #[error("notification source event is invalid")]
    InvalidEvent,
    #[error("notification source provider rejected the event")]
    ProviderRejected,
    #[error("notification source provider failed")]
    ProviderFailure { retryable: bool },
    #[error("notification recipient policy is unavailable")]
    RecipientPolicyFailure { retryable: bool },
    #[error("notification tenant capability is disabled at commit time")]
    TenantCapabilityDisabled,
    #[error("notification tenant policy revision changed before commit")]
    TenantPolicyRevisionChanged,
    #[error("notification tenant policy commit guard failed")]
    TenantPolicyCommitFailure { retryable: bool },
    #[error("notification source event identity conflicts with an existing inbox record")]
    SourceIdentityConflict,
    #[error("notification fan-out lease is unavailable")]
    LeaseUnavailable,
    #[error("notification fan-out retry budget exhausted")]
    RetryBudgetExhausted,
    #[error("notification fan-out cursor did not advance")]
    CursorDidNotAdvance,
    #[error("notification fan-out descriptor is invalid")]
    InvalidDescriptor,
    #[error("notification fan-out input is invalid: {0}")]
    Validation(String),
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
    #[error(transparent)]
    Serialization(#[from] serde_json::Error),
}

impl NotificationError {
    pub const fn stable_code(&self) -> &'static str {
        match self {
            Self::SourceUnavailable => "NOTIFICATION_SOURCE_UNAVAILABLE",
            Self::UnsupportedEvent => "NOTIFICATION_SOURCE_EVENT_UNSUPPORTED",
            Self::InvalidEvent => "NOTIFICATION_SOURCE_EVENT_INVALID",
            Self::ProviderRejected => "NOTIFICATION_SOURCE_EVENT_REJECTED",
            Self::ProviderFailure { .. } => "NOTIFICATION_SOURCE_PROVIDER_FAILURE",
            Self::RecipientPolicyFailure { .. } => "NOTIFICATION_RECIPIENT_POLICY_FAILURE",
            Self::TenantCapabilityDisabled => "NOTIFICATION_TENANT_CAPABILITY_DISABLED",
            Self::TenantPolicyRevisionChanged => "NOTIFICATION_TENANT_POLICY_REVISION_CHANGED",
            Self::TenantPolicyCommitFailure { .. } => "NOTIFICATION_TENANT_POLICY_COMMIT_FAILURE",
            Self::SourceIdentityConflict => "NOTIFICATION_SOURCE_IDENTITY_CONFLICT",
            Self::LeaseUnavailable => "NOTIFICATION_FANOUT_LEASE_UNAVAILABLE",
            Self::RetryBudgetExhausted => "NOTIFICATION_FANOUT_RETRY_EXHAUSTED",
            Self::CursorDidNotAdvance => "NOTIFICATION_FANOUT_CURSOR_STALLED",
            Self::InvalidDescriptor => "NOTIFICATION_FANOUT_DESCRIPTOR_INVALID",
            Self::Validation(_) => "NOTIFICATION_VALIDATION_ERROR",
            Self::Database(_) => "NOTIFICATION_DATABASE_ERROR",
            Self::Serialization(_) => "NOTIFICATION_SERIALIZATION_ERROR",
        }
    }

    pub const fn is_retryable(&self) -> bool {
        match self {
            Self::SourceUnavailable
            | Self::LeaseUnavailable
            | Self::Database(_)
            | Self::TenantCapabilityDisabled
            | Self::TenantPolicyRevisionChanged => true,
            Self::ProviderFailure { retryable }
            | Self::RecipientPolicyFailure { retryable }
            | Self::TenantPolicyCommitFailure { retryable } => *retryable,
            Self::UnsupportedEvent
            | Self::InvalidEvent
            | Self::ProviderRejected
            | Self::SourceIdentityConflict
            | Self::RetryBudgetExhausted
            | Self::CursorDidNotAdvance
            | Self::InvalidDescriptor
            | Self::Validation(_)
            | Self::Serialization(_) => false,
        }
    }
}

impl From<NotificationProviderError> for NotificationError {
    fn from(error: NotificationProviderError) -> Self {
        match error {
            NotificationProviderError::CapabilityUnavailable { retryable }
            | NotificationProviderError::Internal { retryable } => {
                Self::ProviderFailure { retryable }
            }
            NotificationProviderError::InvalidEvent => Self::InvalidEvent,
            NotificationProviderError::Rejected => Self::ProviderRejected,
        }
    }
}

impl From<NotificationError> for rustok_core::Error {
    fn from(error: NotificationError) -> Self {
        match error {
            NotificationError::Validation(msg) => rustok_core::Error::Validation(msg),
            NotificationError::Database(err) => rustok_core::Error::Database(err),
            NotificationError::Serialization(err) => rustok_core::Error::Serialization(err),
            other => rustok_core::Error::Internal(other.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_error_converts_to_core_error() {
        let validation = NotificationError::Validation("invalid payload".to_string());
        let core_err: rustok_core::Error = validation.into();
        assert!(matches!(core_err, rustok_core::Error::Validation(_)));

        let source_unavail = NotificationError::SourceUnavailable;
        let core_err: rustok_core::Error = source_unavail.into();
        assert!(matches!(core_err, rustok_core::Error::Internal(_)));

        let serialization = serde_json::from_str::<serde_json::Value>("{invalid").unwrap_err();
        let ser_err = NotificationError::Serialization(serialization);
        let core_err: rustok_core::Error = ser_err.into();
        assert!(matches!(core_err, rustok_core::Error::Serialization(_)));
    }
}
