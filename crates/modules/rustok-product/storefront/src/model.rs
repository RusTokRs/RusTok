pub use rustok_pricing_storefront::PricingResolutionContext;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductCatalogSearchOption {
    pub value: String,
    pub label: String,
}

/// Structural category metadata from the same directory as catalog filters.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductCatalogCategoryOption {
    pub value: String,
    pub label: String,
    pub name: String,
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ProductCatalogSearchOptions {
    pub category_options: Vec<ProductCatalogCategoryOption>,
    pub attribute_options: Vec<ProductCatalogSearchOption>,
}

/// One selectable facet bucket with the live product count for the current filter set.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductCatalogFacetValue {
    /// `code=<value>` payload: an option id for dictionary attributes, `true`/`false` for booleans.
    pub value: String,
    pub label: String,
    pub count: u64,
}

/// A facet the Product owner resolved for the current catalog filter set.
///
/// The facet contract itself lives in `rustok-grid`; this model is the storefront transport shape
/// of it (`GqlStorefrontCatalogFacet` on the GraphQL path, the owner service on the native path).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductCatalogFacet {
    pub code: String,
    pub label: String,
    /// Stored attribute value type, e.g. `select`.
    #[serde(rename = "valueType")]
    pub value_type: String,
    #[serde(rename = "isLocalized")]
    pub is_localized: bool,
    /// False when the value domain is unbounded (text, numeric, date): `values` stays empty.
    #[serde(rename = "isEnumerable")]
    pub is_enumerable: bool,
    /// True when the bucket list was cut at the owner facet-value limit.
    #[serde(rename = "isTruncated")]
    pub is_truncated: bool,
    /// Products matching every other active facet that carry a value for this attribute.
    #[serde(rename = "totalProducts")]
    pub total_products: u64,
    pub values: Vec<ProductCatalogFacetValue>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StorefrontProductsData {
    pub products: ProductList,
    pub selected_product: rustok_ui_transport::UiTransportResult<Option<ProductDetail>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductList {
    #[serde(rename = "priceFilterAvailable", default)]
    pub price_filter_available: Option<bool>,
    pub items: Vec<ProductListItem>,
    pub total: u64,
    pub page: u64,
    #[serde(rename = "perPage")]
    pub per_page: u64,
    #[serde(rename = "hasNext")]
    pub has_next: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductListItem {
    pub id: String,
    pub status: String,
    pub title: String,
    pub handle: String,
    #[serde(rename = "sellerId", default)]
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    #[serde(rename = "productType")]
    pub product_type: Option<String>,
    pub tags: Vec<String>,
    #[serde(rename = "primaryImage", default)]
    pub primary_image: Option<ProductImage>,
    #[serde(rename = "priceFrom", default)]
    pub price_from: Option<ProductListPrice>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "publishedAt")]
    pub published_at: Option<String>,
}

/// Catalog-card media summary resolved by the Product owner.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductImage {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(rename = "mediaId")]
    pub media_id: String,
    pub url: String,
    #[serde(rename = "altText", default)]
    pub alt_text: Option<String>,
    pub position: i32,
}

/// Catalog-card "from" price snapshot resolved by the Product owner.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductListPrice {
    #[serde(rename = "currencyCode")]
    pub currency_code: String,
    pub amount: String,
    #[serde(rename = "compareAtAmount", default)]
    pub compare_at_amount: Option<String>,
    #[serde(rename = "onSale", default)]
    pub on_sale: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SameBrandImage {
    pub media_id: uuid::Uuid,
    pub url: String,
    pub alt_text: Option<String>,
}

/// Public Product discovery card; this rail has no price or buyer state.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SameBrandCard {
    pub id: uuid::Uuid,
    pub title: String,
    pub primary_image: Option<SameBrandImage>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductDetail {
    /// Exact identity of the admitted sole active primary Brand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_brand_id: Option<uuid::Uuid>,
    /// Display name from the admitted sole active primary Brand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_brand_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub same_brand: Vec<SameBrandCard>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_products: Vec<rustok_product_relations_storefront::RelatedProduct>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accessories: Vec<rustok_product_relations_storefront::RelatedProduct>,
    pub id: String,
    #[serde(
        rename = "primaryCategoryId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub primary_category_id: Option<uuid::Uuid>,
    pub status: String,
    #[serde(rename = "sellerId", default)]
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    #[serde(rename = "productType")]
    pub product_type: Option<String>,
    pub tags: Vec<String>,
    #[serde(rename = "catalogTags", default, skip_serializing_if = "Vec::is_empty")]
    pub catalog_tags: Vec<CatalogProductTag>,
    #[serde(rename = "publishedAt")]
    pub published_at: Option<String>,
    /// Locale-resolved product gallery; empty until the product has media.
    #[serde(default)]
    pub images: Vec<ProductImage>,
    pub translations: Vec<ProductTranslation>,
    #[serde(rename = "variantAxes")]
    pub variant_axes: Vec<ProductVariantAxis>,
    pub variants: Vec<ProductVariant>,
    /// Storefront-safe specifications resolved by the Product owner: localized labels and values,
    /// no service attributes, no option ids. Empty when the cataloguer filled nothing for the
    /// storefront.
    #[serde(default)]
    pub attributes: Vec<ProductAttribute>,
}

/// Exact Product-owned catalog relation, separate from free-text tags.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CatalogProductTag {
    pub id: String,
    pub name: String,
}

/// One display-ready product specification.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductAttribute {
    pub code: String,
    pub label: String,
    /// Stored value type, e.g. `select`; `boolean` values keep the `true`/`false` vocabulary so
    /// the storefront renders its own localized copy.
    #[serde(rename = "valueType")]
    pub value_type: String,
    #[serde(rename = "isLocalized")]
    pub is_localized: bool,
    pub values: Vec<ProductAttributeValue>,
}

/// One value of a storefront specification.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductAttributeValue {
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductPricingDetail {
    pub id: String,
    #[serde(rename = "resolutionContext")]
    pub resolution_context: Option<PricingResolutionContext>,
    #[serde(rename = "resolvedAt")]
    pub resolved_at: Option<String>,
    pub variants: Vec<ProductPricingVariant>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductPricingVariant {
    pub id: String,
    pub title: String,
    pub sku: Option<String>,
    #[serde(rename = "effectivePrice")]
    pub effective_price: Option<ProductEffectivePrice>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductPriceSource {
    #[serde(rename = "priceId")]
    pub price_id: String,
    pub kind: String,
    #[serde(rename = "ruleKind")]
    pub rule_kind: Option<String>,
    #[serde(rename = "adjustmentPercent")]
    pub adjustment_percent: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductEffectivePrice {
    pub source: ProductPriceSource,
    #[serde(rename = "currencyCode")]
    pub currency_code: String,
    pub amount: String,
    #[serde(rename = "compareAtAmount")]
    pub compare_at_amount: Option<String>,
    #[serde(rename = "discountPercent", default)]
    pub discount_percent: Option<String>,
    #[serde(rename = "onSale")]
    pub on_sale: bool,
    #[serde(rename = "priceListId", default)]
    pub price_list_id: Option<String>,
    #[serde(rename = "channelId", default)]
    pub channel_id: Option<String>,
    #[serde(rename = "channelSlug", default)]
    pub channel_slug: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductTranslation {
    pub locale: String,
    pub title: String,
    pub handle: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductVariant {
    pub id: String,
    #[serde(rename = "imageId", default)]
    pub image_id: Option<String>,
    pub title: String,
    pub sku: Option<String>,
    #[serde(rename = "inventoryQuantity")]
    pub inventory_quantity: i32,
    #[serde(rename = "inventoryPolicy")]
    pub inventory_policy: String,
    #[serde(rename = "combinationIdentity")]
    pub combination_identity: Option<String>,
    #[serde(rename = "axisValues")]
    pub axis_values: Vec<ProductVariantAxisValue>,
    #[serde(rename = "inStock")]
    pub in_stock: bool,
    pub prices: Vec<ProductPrice>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductPrice {
    #[serde(rename = "currencyCode")]
    pub currency_code: String,
    pub amount: String,
    #[serde(rename = "compareAtAmount")]
    pub compare_at_amount: Option<String>,
    #[serde(rename = "onSale")]
    pub on_sale: bool,
}

/// Projections of Product's existing attribute/option axis ontology, never a second option model.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductVariantAxis {
    pub id: String,
    #[serde(rename = "attributeId")]
    pub attribute_id: String,
    pub name: String,
    pub position: i32,
    #[serde(rename = "allowedValues")]
    pub allowed_values: Vec<ProductVariantAxisOption>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductVariantAxisOption {
    #[serde(rename = "optionId")]
    pub option_id: String,
    pub value: String,
    pub position: i32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProductVariantAxisValue {
    #[serde(rename = "attributeId")]
    pub attribute_id: String,
    #[serde(rename = "optionId")]
    pub option_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogBrandDirectory {
    pub entries: Vec<CatalogBrandOption>,
    pub has_more: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogBrandOption {
    pub id: uuid::Uuid,
    pub name: String,
}
