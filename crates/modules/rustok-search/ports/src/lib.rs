//! Search-owned projection data shared by producers and the Search runtime.
//! This crate does not register modules, grant public visibility, or open a database.

#[cfg(feature = "embedded")]
pub mod embedded;

#[cfg(feature = "public-query")]
pub mod public_query;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const MAX_SEARCH_PROJECTION_PAGE_SIZE: usize = 100;
pub const MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY: usize = 32;

/// Stable internal key for a validated non-neutral Product projection scope.
pub fn product_channel_document_key(
    tenant_id: Uuid,
    product_id: Uuid,
    channel_id: Uuid,
    locale: &str,
) -> String {
    format!("commerce:product-channel:{tenant_id}:{product_id}:{channel_id}:{locale}")
}

/// One document admitted by its source owner for Search-owned persistence.
///
/// Source modules own discovery and visibility. Search owns storage, indexing,
/// ranking and retrieval. A source publishes only content its owner permits
/// for discovery. The host still admits the source and applies request audience
/// policy when serving results.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchProjectionDocument {
    pub document_key: String,
    pub tenant_id: Uuid,
    pub document_id: Uuid,
    pub source_module: String,
    pub entity_type: String,
    pub locale: String,
    pub status: String,
    pub is_public: bool,
    pub title: String,
    pub subtitle: Option<String>,
    pub slug: Option<String>,
    pub handle: Option<String>,
    pub body: String,
    pub keywords_text: String,
    pub facets: Value,
    pub payload: Value,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SearchProjectionPage {
    pub documents: Vec<SearchProjectionDocument>,
    pub next_cursor: Option<String>,
}

/// How much of a source module a single-entity refresh has to replace.
///
/// The owner decides, because only the owner knows which documents depend on a
/// changed row: some entities are replaceable on their own, while an entity that
/// aggregates child documents has to replace that whole child scope. Search never
/// guesses this from an entity-type name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SearchProjectionRefreshScope {
    /// Replace exactly the documents returned for this entity.
    #[default]
    Entity,
    /// Replace the whole tenant scope of the source module.
    Tenant,
}
