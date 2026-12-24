//! Product-owned named Search projection and admission; a host borrows its own native snapshot.
//! The axis witness and document DTOs are storage-independent, so this crate has no ORM/core.
//! No remote transaction or new serving endpoint is implied by this contract.
use crate::{ProductVariantAxisSelection, VariantAxisValueResponse};
use async_trait::async_trait;
use rustok_api::PortContext;
use rustok_search_ports::{
    ProductAxisReadAdmission, ProductAxisReadScope, SearchProjectionDocument,
};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Product-owned localized source inputs, not yet a document-storage or
/// transport contract. They include Variant identities, axis labels and the
/// backorder decision, but never merchant SKU/barcode or combination identity.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchAxisFacts {
    pub tenant_id: Uuid,
    pub product_id: Uuid,
    pub primary_category_id: Option<Uuid>,
    pub locale: String,
    pub channel_slug: Option<String>,
    pub variants: Vec<ProductSearchVariantAxisFacts>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchVariantAxisFacts {
    pub variant_id: Uuid,
    pub source_version: u64,
    pub axis_values: Vec<VariantAxisValueResponse>,
    pub allows_backorder: bool,
}

/// Exact-locale public Product document inputs, from one caller-owned snapshot.
/// `direct_category_ids` are canonical Product assignments; `category_ids` adds
/// active structural/collection ancestors proven by Taxonomy. Virtual-rule
/// evaluation remains separate. Channel-selected base prices and per-SKU
/// availability flags are not personalized quotes or stock reservations.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchDocumentFacts {
    pub axes: ProductSearchAxisFacts,
    pub direct_category_ids: Vec<Uuid>,
    pub category_ids: Vec<Uuid>,
    pub root_attributes: Vec<ProductSearchRootAttributeFacts>,
    pub variant_commerce: Vec<ProductSearchVariantCommerceFacts>,
    pub allowed_channel_slugs: Vec<String>,
    pub title: String,
    pub handle: String,
    pub description: Option<String>,
    pub vendor: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
    pub published_at: chrono::DateTime<chrono::Utc>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// Transaction-bound related-owner inputs for one actual SKU. Inventory counts
/// are deliberately not exported: the proof bit distinguishes a missing channel
/// identity from an explicit zero, while the other flags preserve stock and
/// backorder admission. Base prices follow the document channel but exclude
/// price-list, regional and quantity tiers; they are not a personalized quote.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchVariantCommerceFacts {
    pub variant_id: Uuid,
    pub channel_base_prices: Vec<ProductSearchBasePriceFacts>,
    pub channel_stock_proven: bool,
    pub has_channel_stock: bool,
    pub allows_backorder: bool,
    pub available_to_order: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchBasePriceFacts {
    pub currency_code: String,
    pub amount: rust_decimal::Decimal,
    pub compare_at_amount: Option<rust_decimal::Decimal>,
}

/// Searchable/filterable/sortable root EAV facts. Option identity and the typed
/// scalar are retained separately from localized display labels.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchRootAttributeFacts {
    pub attribute_id: Uuid,
    pub code: String,
    pub facet_label: String,
    pub is_filterable: bool,
    pub is_searchable: bool,
    pub is_sortable: bool,
    pub values: Vec<ProductSearchAttributeValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ProductSearchAttributeValue {
    Text(String),
    Integer(i64),
    Decimal(rust_decimal::Decimal),
    Boolean(bool),
    Date(chrono::NaiveDate),
    Datetime(chrono::DateTime<chrono::Utc>),
    Option {
        option_id: Uuid,
        code: String,
        label: String,
    },
}

/// A named-channel Product copy, not admitted to the ordinary Search corpus.
/// The stable identity includes tenant, Product, Channel UUID, and exact locale.
/// Slug is evidence about the current Channel, not a second identity.
#[derive(Clone, Debug)]
pub struct ProductChannelSearchCopy {
    channel_id: Uuid,
    channel_slug: String,
    document: SearchProjectionDocument,
    variant_commerce: Vec<ProductSearchVariantCommerceFacts>,
}

impl ProductChannelSearchCopy {
    pub fn new(
        channel_id: Uuid,
        channel_slug: String,
        document: SearchProjectionDocument,
        variant_commerce: Vec<ProductSearchVariantCommerceFacts>,
    ) -> Self {
        Self {
            channel_id,
            channel_slug,
            document,
            variant_commerce,
        }
    }

    pub fn channel_id(&self) -> Uuid {
        self.channel_id
    }

    pub fn channel_slug(&self) -> &str {
        &self.channel_slug
    }

    pub fn document(&self) -> &SearchProjectionDocument {
        &self.document
    }

    /// The same typed owner facts serialized into this copy. A composing
    /// filter need not decode the stored wire representation to use them.
    pub fn variant_commerce(&self) -> &[ProductSearchVariantCommerceFacts] {
        &self.variant_commerce
    }

    pub fn into_document(self) -> SearchProjectionDocument {
        self.document
    }
}

/// Witness bound to one admitted Channel and the exact caller transaction.
/// It neither authorizes a new cohort nor acquires an independent transaction.
#[async_trait]
pub trait ProductNamedSearchAdmissionPort: Send + Sync {
    type StorageError: Send;
    async fn resolve_axis_admission(
        &self,
        scope: &ProductAxisReadScope,
        selection: &ProductVariantAxisSelection,
        facet_axes: &[Uuid],
    ) -> Result<ProductAxisReadAdmission, Self::StorageError>;
    async fn project_copies(
        &self,
        product_ids: &[Uuid],
    ) -> Result<BTreeMap<Uuid, ProductChannelSearchCopy>, Self::StorageError>;
}

/// Host-selected owner operations used by named Search. The Channel
/// collaborator is also explicitly selected by the composition root.
#[async_trait]
pub trait ProductNamedSearchReadPort: Send + Sync {
    type Transaction: Sync;
    type ChannelOwner: ?Sized + Sync;
    type StorageError: Send;
    async fn page_named_search_candidates_in(
        &self,
        transaction: &Self::Transaction,
        tenant_id: Uuid,
        locale: &str,
        channel_slug: Option<&str>,
        after: Option<Uuid>,
        page_size: usize,
    ) -> Result<Vec<Uuid>, Self::StorageError>;
    async fn project_channel_search_copy_in(
        &self,
        transaction: &Self::Transaction,
        channel_owner: &Self::ChannelOwner,
        context: PortContext,
        product_id: Uuid,
        channel_id: Uuid,
    ) -> Result<Option<ProductChannelSearchCopy>, Self::StorageError>;
    async fn admit_channel_search_in<'tx>(
        &'tx self,
        transaction: &'tx Self::Transaction,
        channel_owner: &Self::ChannelOwner,
        context: PortContext,
        channel_id: Uuid,
    ) -> Result<
        Option<Box<dyn ProductNamedSearchAdmissionPort<StorageError = Self::StorageError> + 'tx>>,
        Self::StorageError,
    >;
}
