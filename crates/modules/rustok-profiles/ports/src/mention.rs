use rustok_api::StorageScope;
use std::collections::HashMap;

use async_trait::async_trait;
use uuid::Uuid;

/// Only identity is needed when a consumer prepares a mention relation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileMentionTarget {
    pub scope: StorageScope,
    pub user_id: Uuid,
    pub handle: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProfileMentionReadError {
    #[error("profile mention target is unavailable")]
    TargetUnavailable,
    #[error("profile mention storage is unavailable")]
    StorageUnavailable,
    #[error("profile mention lookup failed")]
    LookupFailed,
}

#[async_trait]
pub trait ProfileMentionReader: Send + Sync {
    /// Resolve normalized handles in a bounded, tenant-scoped batch.
    ///
    /// Omit missing and ineligible targets alike. Profiles owns admission:
    /// only active profiles with public or authenticated visibility qualify.
    /// Eligibility is independent of localized profile copy and tags. The
    /// optional locale hints are retained for existing callers but do not
    /// affect the returned identity.
    /// This is a mention eligibility read for a composing owner, not a profile
    /// presentation grant or permission to deliver a notification.
    async fn find_mention_targets(
        &self,
        scope: StorageScope,
        handles: &[String],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError>;
}
