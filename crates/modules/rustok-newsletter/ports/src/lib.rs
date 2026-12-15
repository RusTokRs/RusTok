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
    /// The ordered source list may contain up to 50 unique slugs.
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
    /// Pass the explicitly selected, trusted storefront base to resolve routes
    /// into absolute URLs. Without a selection, only source-provided URLs remain.
    async fn fetch_campaign_content(
        &self,
        context: PortContext,
        campaign_id: Uuid,
        storefront: Option<&NewsletterStorefrontBase>,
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

/// A content owner's canonical route, independent of storefront deployment.
///
/// It identifies content; callers must resolve it against a trusted
/// storefront and its route mapping, not against the current admin page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct NewsletterStorefrontRoute(String);

impl NewsletterStorefrontRoute {
    pub fn new(value: impl Into<String>) -> Result<Self, NewsletterApiError> {
        let value = value.into();
        if !value.starts_with('/')
            || value.starts_with("//")
            || value.len() > 512
            || value.contains(['\\', '#'])
            || value.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(NewsletterApiError::InvalidStorefrontRoute);
        }
        let path = value
            .split_once('?')
            .map_or(value.as_str(), |(path, _)| path);
        let folded = path.to_ascii_lowercase();
        if folded.contains("%2f")
            || folded.contains("%5c")
            || folded
                .split('/')
                .any(|segment| matches!(segment, "." | ".." | "%2e" | "%2e." | ".%2e" | "%2e%2e"))
        {
            return Err(NewsletterApiError::InvalidStorefrontRoute);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Resolve this route on the selected storefront's canonical route mount.
    pub fn resolve_on(&self, storefront: &NewsletterStorefrontBase) -> url::Url {
        let mut destination = storefront.0.clone();
        let (owner_path, query) = self
            .as_str()
            .split_once('?')
            .map_or((self.as_str(), None), |(path, query)| (path, Some(query)));
        let mounted_path = format!("{}{owner_path}", destination.path().trim_end_matches('/'));
        // Set only path and query; the content route can never replace the authority.
        destination.set_path(&mounted_path);
        destination.set_query(query);
        destination
    }
}

/// Base URL of a storefront selected by the trusted host. The path is the
/// canonical route mount, including a locale prefix when required. This does
/// not authorize a storefront or select a route layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewsletterStorefrontBase(url::Url);

impl NewsletterStorefrontBase {
    /// Construct from trusted configuration, never an admin URL, a request
    /// header, or an address supplied by a content provider.
    pub fn new(storefront_base: &str) -> Result<Self, NewsletterApiError> {
        let invalid = || NewsletterApiError::InvalidStorefrontBase;
        let authority = storefront_base
            .strip_prefix("https://")
            .or_else(|| storefront_base.strip_prefix("http://"))
            .and_then(|rest| rest.split(['/', '?', '#']).next())
            .ok_or_else(invalid)?;
        if authority.is_empty() || authority.contains('@') {
            return Err(invalid());
        }
        if storefront_base.contains('\\')
            || storefront_base
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(invalid());
        }
        let destination = url::Url::parse(storefront_base).map_err(|_| invalid())?;
        if !destination.has_host()
            || !destination.username().is_empty()
            || destination.password().is_some()
            || destination.query().is_some()
            || destination.fragment().is_some()
        {
            return Err(invalid());
        }
        Ok(Self(destination))
    }
}

impl TryFrom<String> for NewsletterStorefrontRoute {
    type Error = NewsletterApiError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<NewsletterStorefrontRoute> for String {
    fn from(route: NewsletterStorefrontRoute) -> Self {
        route.0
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
    /// A canonical absolute URL when the source knows its public origin.
    pub url: Option<String>,
    /// A deployment-independent canonical route, not an absolute email link.
    pub storefront_route: Option<NewsletterStorefrontRoute>,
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
    #[error("invalid root-relative Newsletter storefront route")]
    InvalidStorefrontRoute,
    #[error(
        "Newsletter storefront base must be an HTTP(S) URL without credentials, query, or fragment"
    )]
    InvalidStorefrontBase,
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
    fn storefront_route_preserves_the_selected_origin_mount_and_query() {
        let route = NewsletterStorefrontRoute::new("/modules/blog?slug=release%2Dnotes").unwrap();
        for (base, expected) in [
            (
                "https://store.example.test",
                "https://store.example.test/modules/blog?slug=release%2Dnotes",
            ),
            (
                "https://second.example.test:8443/store/fr/",
                "https://second.example.test:8443/store/fr/modules/blog?slug=release%2Dnotes",
            ),
            (
                "https://second.example.test/store/fr",
                "https://second.example.test/store/fr/modules/blog?slug=release%2Dnotes",
            ),
        ] {
            assert_eq!(
                route
                    .resolve_on(&NewsletterStorefrontBase::new(base).unwrap())
                    .as_str(),
                expected
            );
        }
    }

    #[test]
    fn storefront_route_rejects_bad_bases_without_selecting_a_fallback() {
        for base in [
            "",
            "/store/fr",
            "//store.example.test",
            "data:text/plain,store",
            "https://user:secret@store.example.test",
            "https://@store.example.test",
            "https:///store.example.test",
            "https://store.example.test?wrong=1",
            "https://store.example.test/#admin",
            "https://store.example.test\\admin",
            "https://store.example.test\n",
        ] {
            assert!(
                matches!(
                    NewsletterStorefrontBase::new(base),
                    Err(NewsletterApiError::InvalidStorefrontBase)
                ),
                "{base:?}"
            );
        }
    }

    #[test]
    fn storefront_route_serializes_as_the_canonical_owner_key() {
        let route = NewsletterStorefrontRoute::new("/modules/blog?slug=release-notes").unwrap();
        let encoded = serde_json::to_value(&route).unwrap();
        assert_eq!(encoded, "/modules/blog?slug=release-notes");
        assert_eq!(
            serde_json::from_value::<NewsletterStorefrontRoute>(encoded).unwrap(),
            route
        );
    }

    #[test]
    fn storefront_route_rejects_non_local_and_ambiguous_paths() {
        for value in [
            "https://external.example/blog",
            "//external.example/blog",
            "/\\external.example/blog",
            "/%2Fexternal.example/blog",
            "/%5Cevil",
            "/old/../new",
            "/old/%2E./new",
            " /blog",
            "/blog#fragment",
            "/blog?slug=foo\nbar",
        ] {
            assert!(NewsletterStorefrontRoute::new(value).is_err(), "{value:?}");
            let wire = serde_json::to_value(value).unwrap();
            assert!(
                serde_json::from_value::<NewsletterStorefrontRoute>(wire).is_err(),
                "{value:?}"
            );
        }
    }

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
