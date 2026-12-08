use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Exact, access-checked content captured for a published quote target revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumQuoteContentResponse {
    pub target_kind: String,
    pub target_id: Uuid,
    pub revision_id: i64,
    pub snapshot_id: i64,
    pub locale: String,
    pub title: Option<String>,
    /// Canonical stored RichText JSON for the exact quoted revision.
    pub content: String,
    /// Sanitized RichText HTML projection of the exact snapshot.
    pub content_html: String,
    /// Plain-text projection used by previews, notifications and non-HTML clients.
    pub content_plain_text: String,
}

/// Locale selector for quote-content REST reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumQuoteContentQuery {
    pub locale: String,
}
