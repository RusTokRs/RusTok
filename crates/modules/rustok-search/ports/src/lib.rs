//! Search-owned projection data shared by producers and the Search runtime.
//! This crate does not register modules, grant public visibility, or open a database.

#[cfg(feature = "embedded")]
pub mod embedded;

#[cfg(feature = "public-query")]
pub mod public_query;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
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

/// Bounds for an embedded ranked axis facet request. The owner refuses overflow
/// when admitting live dictionary options; SQL limits only the sorted output.
pub const MAX_PRODUCT_AXIS_FACETS: usize = 8;
pub const MAX_PRODUCT_AXIS_FACET_OPTIONS: usize = 8_192;
pub const MAX_PRODUCT_AXIS_FACET_BUCKETS: usize = 20;

/// Maximum host-admitted Product identities checked in one owner witness batch.
pub const MAX_PRODUCT_AXIS_READ_PRODUCTS: usize = 100;
pub const MAX_PRODUCT_AXIS_READ_VARIANTS: usize = 256;

/// Host-authorized candidate scope, never an inventory of all tenant Products.
pub struct ProductAxisReadScope {
    pub tenant_id: Uuid,
    pub locale: String,
    pub products: Vec<Uuid>,
}

/// Current publication and complete SKU membership under an admitted scope.
/// Revisions witness SKU writes, not current prices, stock or localized labels.
#[derive(Debug)]
pub struct ProductAxisWitness {
    pub category_id: Option<Uuid>,
    pub published_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub variants: BTreeMap<Uuid, u64>,
    /// Requested axes that the current effective form grants to this Product.
    pub eligible_axes: Vec<Uuid>,
    /// Actual current assignments, restricted to eligible_axes.
    pub assignments: BTreeMap<Uuid, BTreeMap<Uuid, Uuid>>,
}

/// Request-local Product owner admission from the ranked read transaction.
#[derive(Debug, Default)]
pub struct ProductAxisReadAdmission {
    /// Missing IDs were observed ineligible by the owner, not unprocessed.
    pub products: BTreeMap<Uuid, ProductAxisWitness>,
    pub categories: Vec<Uuid>,
    pub facets: BTreeMap<Uuid, ProductAxisFacetAdmission>,
}

#[derive(Debug, Default)]
pub struct ProductAxisFacetAdmission {
    pub categories: Vec<Uuid>,
    pub options: Vec<Uuid>,
}
