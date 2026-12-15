//! Public Newsletter contracts, independent of storage and transport.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use rustok_api::{PortActor, PortContext, PortError};

#[cfg(feature = "embedded")]
pub mod embedded;

/// Typed port for campaign operations.
///
/// The host must construct the context from an authenticated, tenant-bound
/// user and current effective grants. The adapter checks those grants for
/// each operation. Caller-supplied claims and service actors are not supported.
/// Each operation requires a positive `deadline_ms` (remaining milliseconds).
/// Writes require an idempotency key; an exact retry replays the recorded outcome
/// without reapplying the operation.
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
    ///
    /// Uses the caller's valid, canonicalized request locale for the preview.
    /// Sources choose their own fallback and report the effective item locale.
    async fn fetch_campaign_content(
        &self,
        context: PortContext,
        campaign_id: Uuid,
    ) -> Result<Vec<NewsletterContentItem>, PortError>;
}

/// Trait that source modules (blog, forum, commerce) implement to supply
/// content for newsletter campaigns.
///
/// The newsletter module calls this trait when building campaign content,
/// without knowing the internal structure of the source module.
#[async_trait]
pub trait NewsletterContentProvider: Send + Sync {
    /// Source identifier (e.g., "blog", "forum", "commerce").
    fn source_slug(&self) -> ContentSourceSlug;

    /// Fetch recent content items suitable for newsletter inclusion.
    async fn fetch_content(
        &self,
        request: ContentFetchRequest,
    ) -> Result<Vec<NewsletterContentItem>, NewsletterApiError>;

    /// Check if this provider has any content available for the given tenant.
    async fn has_content(&self, tenant_id: Uuid) -> bool;
}

/// Validated slug for a newsletter content source (e.g., "blog", "forum", "commerce").
///
/// Rules: non-empty, lowercase ASCII alphanumeric + hyphens, 1..63 chars.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContentSourceSlug(String);

impl ContentSourceSlug {
    pub fn new(value: impl Into<String>) -> Result<Self, NewsletterApiError> {
        let value = value.into();
        if value.is_empty() || value.len() > 63 {
            return Err(NewsletterApiError::InvalidSlug(format!(
                "content source slug must be 1-63 characters, got {value:?}"
            )));
        }
        if !value
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
        {
            return Err(NewsletterApiError::InvalidSlug(format!(
                "content source slug must be lowercase ASCII alphanumeric + hyphens, got {value:?}"
            )));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ContentSourceSlug {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A single content item that a source module provides for newsletter inclusion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewsletterContentItem {
    /// Stable identifier within the source (e.g., blog post UUID).
    pub source_id: Uuid,
    /// Which module produced this content.
    pub source_slug: ContentSourceSlug,
    /// Human-readable title.
    pub title: String,
    /// Short summary or excerpt suitable for newsletter display.
    pub summary: Option<String>,
    /// Canonical URL for the content item.
    pub url: Option<String>,
    /// Optional featured image URL.
    pub image_url: Option<String>,
    /// When the content was published or last updated.
    pub published_at: DateTime<Utc>,
    /// Locale of the content item.
    pub locale: String,
    /// Optional structured metadata for template rendering.
    pub metadata: Option<serde_json::Value>,
}

/// Request to fetch recent content items from a source module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentFetchRequest {
    pub tenant_id: Uuid,
    pub source_slug: ContentSourceSlug,
    /// Preferred locale, if provided. Providers retain their normal fallback policy.
    pub locale: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub limit: usize,
}

/// API-level errors for newsletter contracts.
#[derive(Debug, Clone, thiserror::Error)]
pub enum NewsletterApiError {
    #[error("invalid slug: {0}")]
    InvalidSlug(String),
    #[error("invalid status: {0}")]
    InvalidStatus(String),
    #[error("provider not found: {0}")]
    ProviderNotFound(String),
    #[error("content fetch failed: {0}")]
    ContentFetchFailed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_source_slug_accepts_valid_values() {
        assert!(ContentSourceSlug::new("blog").is_ok());
        assert!(ContentSourceSlug::new("forum").is_ok());
        assert!(ContentSourceSlug::new("commerce").is_ok());
    }

    #[test]
    fn content_source_slug_rejects_invalid_values() {
        assert!(ContentSourceSlug::new("").is_err());
        assert!(ContentSourceSlug::new("Blog").is_err());
        assert!(ContentSourceSlug::new(" blog").is_err());
        assert!(ContentSourceSlug::new("blog/extra").is_err());
    }
}
