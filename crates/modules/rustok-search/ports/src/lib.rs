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
/// Opaque source continuation is bounded like the native Index cursor.
pub const MAX_SEARCH_PROJECTION_CURSOR_BYTES: usize = 8 * 1024;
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

/// A source response that cannot satisfy the bounded projection scan contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchProjectionPageError {
    InvalidLimit,
    PageTooLarge,
    InvalidCursor,
    InvalidChildOrder,
}

impl std::fmt::Display for SearchProjectionPageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidLimit => "Search projection page limit is invalid",
            Self::PageTooLarge => "Search projection source exceeded the bounded page size",
            Self::InvalidCursor => "Search projection cursor is empty or exceeds its byte bound",
            Self::InvalidChildOrder => {
                "Search child identities must be non-nil and strictly after the preceding identity"
            }
        })
    }
}

impl std::error::Error for SearchProjectionPageError {}

fn validate_page_limit(limit: usize, len: usize) -> Result<(), SearchProjectionPageError> {
    if !(1..=MAX_SEARCH_PROJECTION_PAGE_SIZE).contains(&limit) {
        return Err(SearchProjectionPageError::InvalidLimit);
    }
    if len > limit {
        return Err(SearchProjectionPageError::PageTooLarge);
    }
    Ok(())
}

impl SearchProjectionPage {
    /// The opaque cursor is independent of visibility: an empty page may
    /// advance. The consumer must additionally reject repeats across its scan.
    pub fn validate_bounds(&self, limit: usize) -> Result<(), SearchProjectionPageError> {
        validate_page_limit(limit, self.documents.len())?;
        if self.next_cursor.as_ref().is_some_and(|cursor| {
            cursor.is_empty() || cursor.len() > MAX_SEARCH_PROJECTION_CURSOR_BYTES
        }) {
            return Err(SearchProjectionPageError::InvalidCursor);
        }
        Ok(())
    }
}

/// Validate the entire child page before applying any child replacements.
/// An owner page shorter than the requested limit is terminal; a full page
/// continues strictly after its last ID. Parent/child authorization is separate.
pub fn validate_projection_child_page(
    ids: &[Uuid],
    after: Option<Uuid>,
    limit: usize,
) -> Result<(), SearchProjectionPageError> {
    validate_page_limit(limit, ids.len())?;
    if after.is_some_and(|id| id.is_nil()) {
        return Err(SearchProjectionPageError::InvalidChildOrder);
    }
    let mut previous = after;
    for &id in ids {
        if id.is_nil() || previous.is_some_and(|previous| id <= previous) {
            return Err(SearchProjectionPageError::InvalidChildOrder);
        }
        previous = Some(id);
    }
    Ok(())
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

#[cfg(test)]
mod projection_page_tests {
    use super::*;

    #[test]
    fn bounded_sparse_page_can_advance_without_visible_documents() {
        let page = SearchProjectionPage {
            documents: vec![],
            next_cursor: Some("opaque-owner-cursor".into()),
        };
        assert_eq!(
            page.validate_bounds(MAX_SEARCH_PROJECTION_PAGE_SIZE),
            Ok(())
        );
        assert_eq!(
            page.validate_bounds(0),
            Err(SearchProjectionPageError::InvalidLimit)
        );
        assert_eq!(
            page.validate_bounds(MAX_SEARCH_PROJECTION_PAGE_SIZE + 1),
            Err(SearchProjectionPageError::InvalidLimit)
        );
        for cursor in [
            String::new(),
            "x".repeat(MAX_SEARCH_PROJECTION_CURSOR_BYTES + 1),
        ] {
            let malformed = SearchProjectionPage {
                next_cursor: Some(cursor),
                ..page.clone()
            };
            assert_eq!(
                malformed.validate_bounds(1),
                Err(SearchProjectionPageError::InvalidCursor)
            );
        }
        assert_eq!(SearchProjectionPage::default().validate_bounds(1), Ok(()));
    }

    #[test]
    fn bounded_document_page_rejects_more_documents_than_requested() {
        let item = SearchProjectionDocument {
            document_key: "owner:item:en".into(),
            tenant_id: Uuid::from_u128(1),
            document_id: Uuid::from_u128(2),
            source_module: "owner".into(),
            entity_type: "item".into(),
            locale: "en".into(),
            status: "published".into(),
            is_public: true,
            title: "Title".into(),
            subtitle: None,
            slug: None,
            handle: None,
            body: String::new(),
            keywords_text: String::new(),
            facets: Value::Null,
            payload: Value::Null,
            published_at: Some(DateTime::UNIX_EPOCH),
            created_at: DateTime::UNIX_EPOCH,
            updated_at: DateTime::UNIX_EPOCH,
        };
        let page = SearchProjectionPage {
            documents: vec![item.clone(), item],
            next_cursor: None,
        };
        assert_eq!(
            page.validate_bounds(1),
            Err(SearchProjectionPageError::PageTooLarge)
        );
        assert_eq!(page.validate_bounds(2), Ok(()));
    }

    #[test]
    fn child_page_rejects_oversized_nil_duplicate_reordered_and_stale_ids() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        let c = Uuid::from_u128(3);
        assert_eq!(validate_projection_child_page(&[b, c], Some(a), 2), Ok(()));
        assert_eq!(validate_projection_child_page(&[], Some(a), 2), Ok(()));
        assert_eq!(
            validate_projection_child_page(&[a, b, c], None, 2),
            Err(SearchProjectionPageError::PageTooLarge)
        );
        for ids in [vec![Uuid::nil()], vec![b, b], vec![c, b], vec![a, b]] {
            assert_eq!(
                validate_projection_child_page(&ids, Some(a), 2),
                Err(SearchProjectionPageError::InvalidChildOrder)
            );
        }
    }
}
