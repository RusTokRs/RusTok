use async_graphql::{Enum, InputObject, Json, MaybeUndefined, SimpleObject};
use rust_decimal::Decimal;
use rustok_product_ports::ProductStatus;
use uuid::Uuid;

use crate::dto;

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum GqlProductStatus {
    Draft,
    Active,
    Archived,
}

impl From<ProductStatus> for GqlProductStatus {
    fn from(status: ProductStatus) -> Self {
        match status {
            ProductStatus::Draft => GqlProductStatus::Draft,
            ProductStatus::Active => GqlProductStatus::Active,
            ProductStatus::Archived => GqlProductStatus::Archived,
        }
    }
}

impl From<GqlProductStatus> for ProductStatus {
    fn from(status: GqlProductStatus) -> Self {
        match status {
            GqlProductStatus::Draft => ProductStatus::Draft,
            GqlProductStatus::Active => ProductStatus::Active,
            GqlProductStatus::Archived => ProductStatus::Archived,
        }
    }
}

/// Catalog-authoritative product detail.
///
/// For pricing-authoritative reads with explicit currency/region/price-list/channel
/// context, use `adminPricingProduct` or `storefrontPricingProduct`.
#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(rename_items = "snake_case")]
pub enum GqlFulfillmentRequirement {
    Digital,
    Physical,
}

#[derive(SimpleObject)]
#[graphql(complex)]
pub struct GqlProduct {
    pub id: Uuid,
    pub status: GqlProductStatus,
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub fulfillment_requirement: GqlFulfillmentRequirement,
    pub shipping_profile_slug: Option<String>,
    pub primary_category_id: Option<Uuid>,
    pub tags: Vec<String>,
    /// Optional custom fields validated against the tenant's active schema.
    pub custom_fields: Option<Json<serde_json::Value>>,
    pub created_at: String,
    pub updated_at: String,
    pub published_at: Option<String>,
    /// Editorial revision; echo it back as `revision` in `updateProduct`.
    pub revision: i32,
    pub translations: Vec<GqlProductTranslation>,
    pub variant_axes: Vec<GqlVariantAxisConfig>,
    pub variants: Vec<GqlVariant>,
    pub images: Vec<GqlProductImage>,
    /// Storefront-safe specifications; empty on admin roots (see `GqlStorefrontProductAttribute`).
    pub attributes: Vec<GqlStorefrontProductAttribute>,
    /// Public tag identities resolved by the same published Product projection.
    pub catalog_tags: Vec<GqlStorefrontCatalogTag>,
    /// Brand bindings owned by `rustok-product::product_brands`, primary first.
    pub brands: Vec<GqlProductBrand>,
    /// Set only after the published storefront Product projection admits the item.
    #[graphql(skip)]
    pub(super) storefront_brand_locale: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlStorefrontCatalogTag {
    pub id: Uuid,
    pub name: String,
}

/// Shopper-facing Brand identity, without admin metadata or media.
#[derive(SimpleObject)]
pub struct GqlStorefrontPrimaryBrand {
    pub id: Uuid,
    pub name: String,
}

#[derive(SimpleObject, Clone)]
pub struct GqlProductBrand {
    pub brand_id: Uuid,
    pub is_primary: bool,
    pub role: String,
    pub position: i32,
    pub brand: Option<GqlBrand>,
}

impl From<dto::ProductBrandResponse> for GqlProductBrand {
    fn from(brand: dto::ProductBrandResponse) -> Self {
        Self {
            brand_id: brand.brand_id,
            is_primary: brand.is_primary,
            role: brand.role,
            position: brand.position,
            brand: None,
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlProductTranslation {
    pub locale: String,
    pub title: String,
    pub handle: String,
    pub description: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

/// One display-ready value of a storefront attribute.
#[derive(SimpleObject)]
pub struct GqlStorefrontProductAttributeValue {
    /// Localized text, option label or formatted number/date; booleans stay `true`/`false`.
    pub text: String,
}

/// One storefront-safe product attribute with its resolved values.
///
/// Filled by the published storefront detail root; admin roots read attributes through the catalog
/// schema form and therefore return an empty list here.
#[derive(SimpleObject)]
pub struct GqlStorefrontProductAttribute {
    pub code: String,
    pub label: String,
    pub value_type: String,
    pub is_localized: bool,
    pub values: Vec<GqlStorefrontProductAttributeValue>,
}

#[derive(SimpleObject)]
pub struct GqlVariantAxisConfig {
    pub id: Uuid,
    pub attribute_id: Uuid,
    pub code: String,
    pub name: String,
    pub position: i32,
    pub allowed_values: Vec<GqlAxisAllowedValue>,
}

#[derive(SimpleObject)]
pub struct GqlAxisAllowedValue {
    pub option_id: Uuid,
    pub value: String,
    pub position: i32,
}

#[derive(SimpleObject)]
pub struct GqlVariantAxisValue {
    pub attribute_id: Uuid,
    pub option_id: Uuid,
    pub code: Option<String>,
    pub label: Option<String>,
}

/// Catalog variant snapshot returned by the generic product roots.
#[derive(SimpleObject)]
pub struct GqlVariant {
    pub id: Uuid,
    pub image_id: Option<Uuid>,
    pub revision: String,
    pub weight: Option<String>,
    pub weight_unit: Option<String>,
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub title: String,
    pub combination_identity: Option<String>,
    pub axis_values: Vec<GqlVariantAxisValue>,
    /// Catalog-side compatibility price snapshot.
    ///
    /// This field is kept for catalog/product consumers and legacy fallbacks, but
    /// it is not the pricing-authoritative contract once `rustok-pricing` is present.
    #[graphql(
        deprecation = "Catalog compatibility snapshot only; use adminPricingProduct/storefrontPricingProduct or rustok-pricing module surfaces for pricing-authoritative reads."
    )]
    pub prices: Vec<GqlPrice>,
    pub inventory_quantity: i32,
    pub inventory_policy: String,
    pub in_stock: bool,
}

/// Catalog price snapshot without effective pricing context.
#[derive(SimpleObject)]
pub struct GqlPrice {
    pub currency_code: String,
    pub amount: String,
    pub compare_at_amount: Option<String>,
    pub on_sale: bool,
}

#[derive(SimpleObject)]
#[graphql(complex)]
pub struct GqlProductImage {
    pub id: Uuid,
    pub media_id: Uuid,
    #[graphql(skip)]
    pub url: String,
    pub alt_text: Option<String>,
    pub position: i32,
    pub translations: Vec<GqlProductImageTranslation>,
}

#[derive(SimpleObject)]
pub struct GqlProductImageTranslation {
    pub locale: String,
    pub alt_text: Option<String>,
}

/// Storefront catalog-card image summary owned by the Product module.
#[derive(SimpleObject)]
#[graphql(complex)]
pub struct GqlProductListImage {
    pub media_id: Uuid,
    #[graphql(skip)]
    pub url: String,
    pub alt_text: Option<String>,
    pub position: i32,
}

/// Storefront catalog-card "from" price snapshot owned by the Product module.
#[derive(SimpleObject)]
pub struct GqlProductListPrice {
    pub currency_code: String,
    pub amount: String,
    pub compare_at_amount: Option<String>,
    pub on_sale: bool,
}

#[derive(SimpleObject)]
pub struct GqlProductList {
    pub price_filter_available: Option<bool>,
    pub items: Vec<GqlProductListItem>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(SimpleObject)]
pub struct GqlProductListItem {
    pub id: Uuid,
    pub status: GqlProductStatus,
    pub title: String,
    pub handle: String,
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub tags: Vec<String>,
    /// Lowest-position image of the product; `null` when the product has none.
    pub primary_image: Option<GqlProductListImage>,
    /// Cheapest base variant price in the requested or derived currency.
    pub price_from: Option<GqlProductListPrice>,
    pub created_at: String,
    pub published_at: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlProductAttributeList {
    pub items: Vec<GqlProductAttributeSummary>,
    pub total: u64,
}

#[derive(SimpleObject)]
pub struct GqlProductAttributeSummary {
    pub id: Uuid,
    pub code: String,
    pub value_type: String,
    pub scope: String,
    pub is_localized: bool,
    pub is_filterable: bool,
    pub is_searchable: bool,
    pub is_sortable: bool,
    pub show_on_storefront: bool,
    pub label: String,
}

#[derive(SimpleObject)]
pub struct GqlCatalogCategoryList {
    pub items: Vec<GqlCatalogCategorySummary>,
    pub total: u64,
}

#[derive(SimpleObject)]
pub struct GqlCatalogCategorySummary {
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub code: String,
    pub slug: String,
    pub path: String,
    pub kind: String,
    pub name: String,
}

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum GqlCatalogCategoryDeleteDependency {
    ChildCategory,
    PrimaryProduct,
    ProductAssignment,
    VirtualProductAssignment,
    VirtualSubtreeRule,
    ClonedSchemaSource,
    InheritedAttributeGroup,
    ExternalAttributeGroupBinding,
    LocalSchemaAssignment,
    LocalAttributeGroup,
    LocalAttributeBinding,
    LocalSeo,
    Image,
    Cover,
}

impl From<rustok_product_ports::CatalogCategoryDeleteDependency>
    for GqlCatalogCategoryDeleteDependency
{
    fn from(value: rustok_product_ports::CatalogCategoryDeleteDependency) -> Self {
        use rustok_product_ports::CatalogCategoryDeleteDependency as Owner;
        match value {
            Owner::ChildCategory => Self::ChildCategory,
            Owner::PrimaryProduct => Self::PrimaryProduct,
            Owner::ProductAssignment => Self::ProductAssignment,
            Owner::VirtualProductAssignment => Self::VirtualProductAssignment,
            Owner::VirtualSubtreeRule => Self::VirtualSubtreeRule,
            Owner::ClonedSchemaSource => Self::ClonedSchemaSource,
            Owner::InheritedAttributeGroup => Self::InheritedAttributeGroup,
            Owner::ExternalAttributeGroupBinding => Self::ExternalAttributeGroupBinding,
            Owner::LocalSchemaAssignment => Self::LocalSchemaAssignment,
            Owner::LocalAttributeGroup => Self::LocalAttributeGroup,
            Owner::LocalAttributeBinding => Self::LocalAttributeBinding,
            Owner::LocalSeo => Self::LocalSeo,
            Owner::Image => Self::Image,
            Owner::Cover => Self::Cover,
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlCatalogCategoryDeletePreflight {
    pub category_id: Uuid,
    /// Advisory blockers, not an authorization or a promise that deletion will succeed.
    pub dependencies: Vec<GqlCatalogCategoryDeleteDependency>,
}

impl From<rustok_product_ports::CatalogCategoryDeletePreflight>
    for GqlCatalogCategoryDeletePreflight
{
    fn from(value: rustok_product_ports::CatalogCategoryDeletePreflight) -> Self {
        Self {
            category_id: value.category_id,
            dependencies: value.dependencies.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlCatalogCategorySeoCopy {
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlCatalogCategorySeoSnapshot {
    pub category_id: Uuid,
    pub locale: String,
    /// Opaque Product SEO resource revision, even if the exact locale has no copy.
    pub resource_revision: String,
    /// Null denotes absence, not fallback or an unavailable owner.
    pub copy: Option<GqlCatalogCategorySeoCopy>,
}

impl From<rustok_product_ports::CatalogCategorySeoSnapshot> for GqlCatalogCategorySeoSnapshot {
    fn from(value: rustok_product_ports::CatalogCategorySeoSnapshot) -> Self {
        Self {
            category_id: value.category_id,
            locale: value.locale,
            resource_revision: value.resource_revision,
            copy: value.copy.map(|copy| GqlCatalogCategorySeoCopy {
                meta_title: copy.meta_title,
                meta_description: copy.meta_description,
            }),
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlCatalogCategoryCopy {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlCatalogCategoryCopySnapshot {
    pub category_id: Uuid,
    pub locale: String,
    /// Positive decimal owner revision, encoded as text to retain all i64 bits.
    pub owner_revision: String,
    /// Null means the exact locale does not exist. No fallback copy is returned.
    pub copy: Option<GqlCatalogCategoryCopy>,
}

impl From<rustok_product_ports::ProductTaxonomyCategoryCopySnapshot>
    for GqlCatalogCategoryCopySnapshot
{
    fn from(value: rustok_product_ports::ProductTaxonomyCategoryCopySnapshot) -> Self {
        Self {
            category_id: value.category_id,
            locale: value.locale,
            owner_revision: value.owner_revision.to_string(),
            copy: value.copy.map(|copy| GqlCatalogCategoryCopy {
                name: copy.name,
                slug: copy.slug,
                description: copy.description,
            }),
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlCatalogCategoryPlacement {
    pub category_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub position: i32,
}

impl From<rustok_product_ports::CatalogCategoryPlacementRecord> for GqlCatalogCategoryPlacement {
    fn from(value: rustok_product_ports::CatalogCategoryPlacementRecord) -> Self {
        Self {
            category_id: value.category_id,
            parent_id: value.parent_id,
            position: value.position,
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlCatalogCategoryMoveSnapshot {
    pub category_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub position: i32,
    /// Positive canonical Category owner revision, encoded as decimal text.
    pub owner_revision: String,
    pub destination_parent_id: Option<Uuid>,
    /// Ordered destination siblings, excluding the category being moved.
    pub destination_sibling_ids: Vec<Uuid>,
}

impl From<rustok_product_ports::CatalogCategoryMoveSnapshot> for GqlCatalogCategoryMoveSnapshot {
    fn from(value: rustok_product_ports::CatalogCategoryMoveSnapshot) -> Self {
        Self {
            category_id: value.category_id,
            parent_id: value.parent_id,
            position: value.position,
            owner_revision: value.owner_revision.to_string(),
            destination_parent_id: value.destination_parent_id,
            destination_sibling_ids: value.destination_sibling_ids,
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlProductCatalogSearchOption {
    pub value: String,
    pub label: String,
    /// Localized short category name; unset for attribute options.
    pub name: Option<String>,
    /// Exact parent category selected from the same directory.
    pub parent_id: Option<String>,
    /// Media-resolved URL for a displayed Shop root; no raw reference or storage path.
    pub image_url: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlProductCatalogSearchOptions {
    pub category_options: Vec<GqlProductCatalogSearchOption>,
    pub attribute_options: Vec<GqlProductCatalogSearchOption>,
}

#[derive(SimpleObject)]
pub struct GqlProductAttributeSchemaList {
    pub items: Vec<GqlProductAttributeSchemaSummary>,
    pub total: u64,
}

#[derive(SimpleObject)]
pub struct GqlProductAttributeSchemaSummary {
    pub id: Uuid,
    pub code: String,
    pub name: String,
}

#[derive(SimpleObject)]
pub struct GqlProductEffectiveForm {
    pub category_id: Uuid,
    pub attributes: Vec<GqlProductEffectiveFormAttribute>,
    pub detached_attribute_ids: Vec<Uuid>,
}

#[derive(SimpleObject)]
pub struct GqlProductEffectiveFormAttribute {
    pub attribute_id: Uuid,
    pub code: String,
    pub label: String,
    pub value_type: String,
    pub scope: String,
    pub is_localized: bool,
    pub options: Vec<GqlProductAttributeOption>,
    pub group_code: Option<String>,
    pub group_label: Option<String>,
    pub is_required: bool,
    pub is_disabled: bool,
    pub position: i32,
    pub source: String,
    pub variant_axis_policy: String,
    pub default_variant_axis: bool,
    /// Effective validation rules: attribute-level `validation` merged with the schema and category
    /// `validation_overrides` that apply to this binding.
    pub validation: Json<serde_json::Value>,
}

#[derive(SimpleObject)]
pub struct GqlProductAttributeOption {
    pub id: Uuid,
    pub code: String,
    pub label: String,
    pub position: i32,
}

#[derive(SimpleObject)]
pub struct GqlProductAttributeValue {
    pub attribute_id: Uuid,
    pub kind: String,
    pub text: Option<String>,
    pub integer: Option<i64>,
    pub decimal: Option<String>,
    pub boolean: Option<bool>,
    pub date: Option<String>,
    pub datetime: Option<String>,
    pub option_id: Option<Uuid>,
    pub option_ids: Option<Vec<Uuid>>,
    pub json: Option<Json<serde_json::Value>>,
    pub detached: bool,
}

#[derive(SimpleObject)]
pub struct GqlAdminOrderDetail {
    pub order: GqlOrder,
    pub payment_collection: Option<GqlPaymentCollection>,
    pub fulfillment: Option<GqlFulfillment>,
}

#[derive(SimpleObject)]
pub struct GqlCustomer {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Option<Uuid>,
    pub email: String,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub phone: Option<String>,
    pub locale: Option<String>,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(SimpleObject)]
pub struct GqlRegion {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub currency_code: String,
    pub tax_provider_id: Option<String>,
    pub tax_rate: String,
    pub tax_included: bool,
    pub country_tax_policies: Vec<GqlRegionCountryTaxPolicy>,
    pub countries: Vec<String>,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
    pub requested_locale: Option<String>,
    pub effective_locale: Option<String>,
    pub available_locales: Vec<String>,
    pub translations: Vec<GqlRegionTranslation>,
}

#[derive(SimpleObject)]
pub struct GqlRegionTranslation {
    pub locale: String,
    pub name: String,
}

#[derive(SimpleObject)]
pub struct GqlRegionCountryTaxPolicy {
    pub country_code: String,
    pub tax_rate: String,
    pub tax_included: bool,
}

#[derive(SimpleObject)]
pub struct GqlShippingOption {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub currency_code: String,
    pub amount: String,
    pub provider_id: String,
    pub active: bool,
    pub allowed_shipping_profile_slugs: Option<Vec<String>>,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
    pub requested_locale: Option<String>,
    pub effective_locale: Option<String>,
    pub available_locales: Vec<String>,
    pub translation_revision: String,
    pub translations: Vec<GqlShippingOptionTranslation>,
}

#[derive(SimpleObject)]
pub struct GqlShippingOptionTranslation {
    pub locale: String,
    pub name: String,
}

#[derive(SimpleObject)]
pub struct GqlShippingProfile {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub active: bool,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
    pub requested_locale: Option<String>,
    pub effective_locale: Option<String>,
    pub available_locales: Vec<String>,
    pub translations: Vec<GqlShippingProfileTranslation>,
}

#[derive(SimpleObject)]
pub struct GqlShippingProfileTranslation {
    pub locale: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlShippingProfileList {
    pub items: Vec<GqlShippingProfile>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(SimpleObject)]
pub struct GqlShippingOptionList {
    pub items: Vec<GqlShippingOption>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(SimpleObject)]
pub struct GqlStoreContext {
    pub region: Option<GqlRegion>,
    pub locale: String,
    pub default_locale: String,
    pub available_locales: Vec<String>,
    pub currency_code: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlPricingChannelOption {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub is_active: bool,
    pub is_default: bool,
    pub status: String,
}

#[derive(SimpleObject)]
pub struct GqlActivePriceListOption {
    pub id: Uuid,
    pub name: String,
    pub list_type: String,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub rule_kind: Option<String>,
    pub adjustment_percent: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlStorefrontPricingCatalog {
    pub items: Vec<GqlStorefrontPricingCatalogItem>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(SimpleObject)]
pub struct GqlStorefrontPricingCatalogItem {
    pub id: Uuid,
    pub title: String,
    pub handle: String,
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub created_at: String,
    pub published_at: Option<String>,
    pub variant_count: u64,
    pub sale_variant_count: u64,
    pub currencies: Vec<String>,
}

impl From<rustok_pricing_ports::StorefrontPricingProductList> for GqlStorefrontPricingCatalog {
    fn from(page: rustok_pricing_ports::StorefrontPricingProductList) -> Self {
        Self {
            total: page.total,
            page: page.page,
            per_page: page.per_page,
            has_next: page.has_next,
            items: page
                .items
                .into_iter()
                .map(|item| GqlStorefrontPricingCatalogItem {
                    id: item.id,
                    title: item.title,
                    handle: item.handle,
                    seller_id: item.seller_id,
                    vendor: item.vendor,
                    product_type: item.product_type,
                    created_at: item.created_at.to_rfc3339(),
                    published_at: item.published_at.map(|time| time.to_rfc3339()),
                    variant_count: item.variant_count,
                    sale_variant_count: item.sale_variant_count,
                    currencies: item.currencies,
                })
                .collect(),
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlPricingResolutionContext {
    pub currency_code: String,
    pub region_id: Option<Uuid>,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub quantity: i32,
}

impl From<rustok_pricing_ports::PriceResolutionContext> for GqlPricingResolutionContext {
    fn from(context: rustok_pricing_ports::PriceResolutionContext) -> Self {
        Self {
            currency_code: context.currency_code,
            region_id: context.region_id,
            price_list_id: context.price_list_id,
            channel_id: context.channel_id,
            channel_slug: context.channel_slug,
            quantity: context.quantity.unwrap_or(1),
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlPricingPriceSource {
    pub price_id: Uuid,
    pub kind: String,
    pub rule_kind: Option<String>,
    pub adjustment_percent: Option<String>,
}

impl From<rustok_pricing_ports::PriceResolutionSource> for GqlPricingPriceSource {
    fn from(source: rustok_pricing_ports::PriceResolutionSource) -> Self {
        let price_id = source.price_id();
        let kind = source.kind().to_string();
        let (rule_kind, adjustment_percent) = match source {
            rustok_pricing_ports::PriceResolutionSource::PriceListRule { rule, .. } => (
                Some(
                    match rule.kind {
                        rustok_pricing_ports::PriceListRuleKind::PercentageDiscount => {
                            "percentage_discount"
                        }
                    }
                    .to_string(),
                ),
                Some(rule.adjustment_percent.normalize().to_string()),
            ),
            rustok_pricing_ports::PriceResolutionSource::Base { .. }
            | rustok_pricing_ports::PriceResolutionSource::PriceListOverride { .. } => (None, None),
        };
        Self {
            price_id,
            kind,
            rule_kind,
            adjustment_percent,
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlPricingEffectivePrice {
    pub source: GqlPricingPriceSource,
    pub currency_code: String,
    pub amount: String,
    pub compare_at_amount: Option<String>,
    pub discount_percent: Option<String>,
    pub on_sale: bool,
    pub region_id: Option<Uuid>,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub min_quantity: Option<i32>,
    pub max_quantity: Option<i32>,
}

#[derive(SimpleObject)]
pub struct GqlPricingPrice {
    pub currency_code: String,
    pub amount: String,
    pub compare_at_amount: Option<String>,
    pub discount_percent: Option<String>,
    pub on_sale: bool,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub min_quantity: Option<i32>,
    pub max_quantity: Option<i32>,
}

#[derive(SimpleObject)]
pub struct GqlPricingVariant {
    pub id: Uuid,
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub title: String,
    pub combination_identity: Option<String>,
    pub prices: Vec<GqlPricingPrice>,
    pub effective_price: Option<GqlPricingEffectivePrice>,
}

#[derive(SimpleObject)]
pub struct GqlPricingProductDetail {
    pub resolution_context: Option<GqlPricingResolutionContext>,
    pub resolved_at: Option<String>,
    pub id: Uuid,
    pub status: String,
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub published_at: Option<String>,
    pub translations: Vec<GqlProductTranslation>,
    pub variants: Vec<GqlPricingVariant>,
}

#[derive(SimpleObject)]
pub struct GqlPricingAdjustmentPreview {
    pub kind: String,
    pub currency_code: String,
    pub current_amount: String,
    pub base_amount: String,
    pub adjustment_percent: String,
    pub adjusted_amount: String,
    pub compare_at_amount: Option<String>,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
}

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum GqlAdminCartPromotionKind {
    PercentageDiscount,
    FixedDiscount,
}

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum GqlAdminCartPromotionScope {
    Cart,
    LineItem,
    Shipping,
}

#[derive(InputObject)]
pub struct AdminCartPromotionInput {
    pub kind: GqlAdminCartPromotionKind,
    pub scope: GqlAdminCartPromotionScope,
    pub line_item_id: Option<Uuid>,
    pub source_id: String,
    pub discount_percent: Option<String>,
    pub amount: Option<String>,
    pub metadata: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlCartPromotionPreview {
    pub kind: String,
    pub scope: String,
    pub line_item_id: Option<Uuid>,
    pub currency_code: String,
    pub base_amount: String,
    pub adjustment_amount: String,
    pub adjusted_amount: String,
}

#[derive(SimpleObject)]
pub struct GqlCart {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub customer_id: Option<Uuid>,
    pub email: Option<String>,
    pub region_id: Option<Uuid>,
    pub country_code: Option<String>,
    pub locale_code: Option<String>,
    pub selected_shipping_option_id: Option<Uuid>,
    pub status: String,
    pub currency_code: String,
    pub subtotal_amount: String,
    pub adjustment_total: String,
    pub shipping_total: String,
    pub total_amount: String,
    pub tax_total: String,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    pub line_items: Vec<GqlCartLineItem>,
    pub adjustments: Vec<GqlCartAdjustment>,
    pub tax_lines: Vec<GqlCartTaxLine>,
    pub delivery_groups: Vec<GqlCartDeliveryGroup>,
}

#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(rename_items = "snake_case")]
pub enum GqlCartFulfillmentRequirement {
    Digital,
    Physical,
}

#[derive(SimpleObject)]
pub struct GqlCartLineItem {
    pub id: Uuid,
    pub cart_id: Uuid,
    pub product_id: Option<Uuid>,
    pub variant_id: Option<Uuid>,
    pub fulfillment_requirement: GqlCartFulfillmentRequirement,
    pub shipping_profile_slug: Option<String>,
    pub seller_id: Option<String>,
    pub sku: Option<String>,
    pub title: String,
    pub quantity: i32,
    pub unit_price: String,
    pub total_price: String,
    pub currency_code: String,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(SimpleObject)]
pub struct GqlCartAdjustment {
    pub id: Uuid,
    pub cart_id: Uuid,
    pub line_item_id: Option<Uuid>,
    pub source_type: String,
    pub source_id: Option<String>,
    pub amount: String,
    pub currency_code: String,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(SimpleObject)]
pub struct GqlCartTaxLine {
    pub id: Uuid,
    pub cart_id: Uuid,
    pub line_item_id: Option<Uuid>,
    pub shipping_option_id: Option<Uuid>,
    pub description: Option<String>,
    pub provider_id: String,
    pub rate: String,
    pub amount: String,
    pub currency_code: String,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(SimpleObject)]
pub struct GqlCartDeliveryGroup {
    pub shipping_profile_slug: String,
    pub seller_id: Option<String>,
    pub line_item_ids: Vec<Uuid>,
    pub selected_shipping_option_id: Option<Uuid>,
    pub available_shipping_options: Vec<GqlCartShippingOptionSummary>,
}

#[derive(SimpleObject)]
pub struct GqlCartShippingOptionSummary {
    pub id: Uuid,
    pub name: String,
    pub currency_code: String,
    pub amount: String,
    pub provider_id: String,
    pub active: bool,
    pub metadata: String,
}

#[derive(SimpleObject)]
pub struct GqlCompleteCheckout {
    pub cart: GqlCart,
    pub order: GqlOrder,
    pub payment_collection: GqlPaymentCollection,
    pub fulfillment: Option<GqlFulfillment>,
    pub fulfillments: Vec<GqlFulfillment>,
    pub context: GqlStoreContext,
}

#[derive(SimpleObject)]
pub struct GqlStoreCart {
    pub cart: GqlCart,
    pub context: GqlStoreContext,
}

#[derive(SimpleObject)]
pub struct GqlOrder {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub customer_id: Option<Uuid>,
    pub status: String,
    pub currency_code: String,
    pub subtotal_amount: String,
    pub adjustment_total: String,
    pub shipping_total: String,
    pub total_amount: String,
    pub tax_total: String,
    pub tax_included: bool,
    pub metadata: String,
    pub payment_id: Option<String>,
    pub payment_method: Option<String>,
    pub tracking_number: Option<String>,
    pub carrier: Option<String>,
    pub cancellation_reason: Option<String>,
    pub delivered_signature: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub confirmed_at: Option<String>,
    pub paid_at: Option<String>,
    pub shipped_at: Option<String>,
    pub delivered_at: Option<String>,
    pub cancelled_at: Option<String>,
    pub line_items: Vec<GqlOrderLineItem>,
    pub adjustments: Vec<GqlOrderAdjustment>,
    pub tax_lines: Vec<GqlOrderTaxLine>,
}

#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(rename_items = "snake_case")]
pub enum GqlOrderFulfillmentRequirement {
    Digital,
    Physical,
}

#[derive(SimpleObject)]
pub struct GqlOrderLineItem {
    pub id: Uuid,
    pub order_id: Uuid,
    pub product_id: Option<Uuid>,
    pub variant_id: Option<Uuid>,
    pub fulfillment_requirement: GqlOrderFulfillmentRequirement,
    pub shipping_profile_slug: Option<String>,
    pub seller_id: Option<String>,
    pub sku: Option<String>,
    pub title: String,
    pub quantity: i32,
    pub unit_price: String,
    pub total_price: String,
    pub currency_code: String,
    pub metadata: String,
    pub created_at: String,
}

#[derive(SimpleObject)]
pub struct GqlOrderAdjustment {
    pub id: Uuid,
    pub order_id: Uuid,
    pub line_item_id: Option<Uuid>,
    pub source_type: String,
    pub source_id: Option<String>,
    pub amount: String,
    pub currency_code: String,
    pub metadata: String,
    pub created_at: String,
}

#[derive(SimpleObject)]
pub struct GqlOrderTaxLine {
    pub id: Uuid,
    pub order_id: Uuid,
    pub line_item_id: Option<Uuid>,
    pub shipping_option_id: Option<Uuid>,
    pub description: Option<String>,
    pub provider_id: String,
    pub rate: String,
    pub amount: String,
    pub currency_code: String,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(SimpleObject)]
pub struct GqlOrderList {
    pub items: Vec<GqlOrder>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(SimpleObject)]
pub struct GqlOrderChange {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub created_by: Uuid,
    pub change_type: String,
    pub status: String,
    pub description: Option<String>,
    pub preview: String,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
    pub applied_at: Option<String>,
    pub cancelled_at: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlOrderChangeList {
    pub items: Vec<GqlOrderChange>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(SimpleObject)]
pub struct GqlOrderReturn {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub reason: Option<String>,
    pub note: Option<String>,
    pub status: String,
    pub resolution_type: Option<String>,
    pub refund_id: Option<Uuid>,
    pub order_change_id: Option<Uuid>,
    pub metadata: String,
    pub items: Vec<GqlOrderReturnItem>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    pub cancelled_at: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlOrderReturnItem {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub return_id: Uuid,
    pub order_id: Uuid,
    pub line_item_id: Uuid,
    pub quantity: i32,
    pub reason: Option<String>,
    pub note: Option<String>,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(SimpleObject)]
pub struct GqlOrderReturnList {
    pub items: Vec<GqlOrderReturn>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(SimpleObject)]
pub struct GqlReturnDecision {
    pub action: String,
    pub order_return: GqlOrderReturn,
    pub refund: Option<GqlRefund>,
    pub order_change: Option<GqlOrderChange>,
    pub metadata: String,
}

#[derive(SimpleObject)]
pub struct GqlPaymentCollection {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub cart_id: Option<Uuid>,
    pub order_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    pub status: String,
    pub currency_code: String,
    pub amount: String,
    pub authorized_amount: String,
    pub captured_amount: String,
    pub refunded_amount: String,
    pub provider_id: Option<String>,
    pub cancellation_reason: Option<String>,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
    pub authorized_at: Option<String>,
    pub captured_at: Option<String>,
    pub cancelled_at: Option<String>,
    pub payments: Vec<GqlPayment>,
    pub refunds: Vec<GqlRefund>,
}

#[derive(SimpleObject)]
pub struct GqlPayment {
    pub id: Uuid,
    pub payment_collection_id: Uuid,
    pub provider_id: String,
    pub provider_payment_id: String,
    pub status: String,
    pub currency_code: String,
    pub amount: String,
    pub captured_amount: String,
    pub error_message: Option<String>,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
    pub authorized_at: Option<String>,
    pub captured_at: Option<String>,
    pub cancelled_at: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlPaymentCollectionList {
    pub items: Vec<GqlPaymentCollection>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(SimpleObject)]
pub struct GqlRefund {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub payment_collection_id: Uuid,
    pub status: String,
    pub currency_code: String,
    pub amount: String,
    pub reason: Option<String>,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
    pub refunded_at: Option<String>,
    pub cancelled_at: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlRefundList {
    pub items: Vec<GqlRefund>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(SimpleObject)]
pub struct GqlFulfillment {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub shipping_option_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    pub status: String,
    pub carrier: Option<String>,
    pub tracking_number: Option<String>,
    pub delivered_note: Option<String>,
    pub cancellation_reason: Option<String>,
    pub items: Vec<GqlFulfillmentItem>,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
    pub shipped_at: Option<String>,
    pub delivered_at: Option<String>,
    pub cancelled_at: Option<String>,
}

#[derive(SimpleObject)]
pub struct GqlFulfillmentItem {
    pub id: Uuid,
    pub fulfillment_id: Uuid,
    pub order_line_item_id: Uuid,
    pub quantity: i32,
    pub shipped_quantity: i32,
    pub delivered_quantity: i32,
    pub metadata: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(SimpleObject)]
pub struct GqlFulfillmentList {
    pub items: Vec<GqlFulfillment>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(InputObject)]
pub struct CreateProductInput {
    pub attribute_values: Option<Vec<ProductAttributeValueBatchInput>>,
    pub translations: Vec<ProductTranslationInput>,
    pub variant_axes: Option<Vec<VariantAxisInputObject>>,
    pub variants: Vec<CreateVariantInput>,
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub primary_category_id: Option<Uuid>,
    pub tags: Option<Vec<String>>,
    /// Optional custom fields validated against the tenant's active schema.
    pub custom_fields: Option<Json<serde_json::Value>>,
    /// Optional brand bindings; multiple brands require exactly one primary.
    pub brands: Option<Vec<ProductBrandInputObject>>,
    pub publish: Option<bool>,
}

#[derive(InputObject)]
pub struct ProductBrandInputObject {
    pub brand_id: Uuid,
    pub is_primary: Option<bool>,
    pub role: Option<String>,
    pub position: Option<i32>,
}

#[derive(InputObject)]
pub struct ProductTranslationInput {
    pub locale: String,
    pub title: String,
    pub handle: Option<String>,
    pub description: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

#[derive(InputObject)]
pub struct CreateProductAttributeInput {
    pub code: String,
    pub value_type: String,
    pub scope: Option<String>,
    pub label: String,
    pub help_text: Option<String>,
    pub is_localized: bool,
    pub is_filterable: bool,
    pub is_searchable: bool,
    pub is_sortable: bool,
    pub show_on_storefront: bool,
    /// Declared validation rules of the attribute (see the Product rule engine schema).
    pub validation: Option<Json<serde_json::Value>>,
}

#[derive(InputObject)]
pub struct CreateProductAttributeOptionInput {
    pub attribute_id: Uuid,
    pub code: String,
    pub label: String,
    pub position: i32,
}

#[derive(InputObject)]
pub struct CreateCatalogCategoryInput {
    pub parent_id: Option<Uuid>,
    pub code: String,
    pub slug: String,
    pub kind: String,
    /// V1 rule as JSON text for virtual categories.
    pub rule_json: Option<String>,
    pub name: String,
    pub description: Option<String>,
}

/// Delete an empty category using the observed owner revision and placement.
#[derive(InputObject)]
pub struct DeleteCatalogCategoryInput {
    pub category_id: Uuid,
    /// Positive decimal owner revision from catalogCategoryCopy.
    pub expected_owner_revision: String,
    /// Null for a root; otherwise the observed parent from catalogCategoryPlacement.
    pub expected_parent_id: Option<Uuid>,
    pub expected_position: i32,
}

/// Replace both Product-owned SEO fields of one exact locale.
#[derive(InputObject)]
pub struct UpdateCatalogCategorySeoInput {
    pub category_id: Uuid,
    pub locale: String,
    /// Pass resourceRevision from catalogCategorySeo unchanged.
    pub expected_resource_revision: String,
    /// Null, omitted or blank clears the title.
    pub meta_title: Option<String>,
    /// Null, omitted or blank clears the description.
    pub meta_description: Option<String>,
}

/// Complete replacement of the copy of one exact locale, not a partial patch.
#[derive(InputObject)]
pub struct UpdateCatalogCategoryCopyInput {
    pub category_id: Uuid,
    pub locale: String,
    /// Owner revision from catalogCategoryCopy, as positive decimal text.
    pub expected_owner_revision: String,
    pub name: String,
    pub slug: String,
    /// Null or omitted clears the description for this locale.
    pub description: Option<String>,
}

#[derive(InputObject)]
pub struct MoveCatalogCategoryInput {
    pub category_id: Uuid,
    pub expected_parent_id: Option<Uuid>,
    pub expected_position: i32,
    /// Positive ownerRevision from catalogCategoryMoveSnapshot, as decimal text.
    pub expected_owner_revision: String,
    /// Must match the requested parent; null represents the root sibling set.
    pub expected_destination_parent_id: Option<Uuid>,
    /// Exact ordered destination sibling IDs from catalogCategoryMoveSnapshot.
    pub expected_destination_sibling_ids: Vec<Uuid>,
    pub parent_id: Option<Uuid>,
    pub position: i32,
}

#[derive(InputObject)]
pub struct CreateProductAttributeSchemaInput {
    pub code: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(InputObject)]
pub struct CreateProductAttributeSchemaGroupInput {
    pub schema_id: Uuid,
    pub code: String,
    pub label: String,
    pub position: i32,
}

#[derive(InputObject)]
pub struct CreateCategoryAttributeGroupInput {
    pub category_id: Uuid,
    pub code: String,
    pub label: String,
    pub position: i32,
}

#[derive(InputObject)]
pub struct SetCategorySchemaModeInput {
    pub category_id: Uuid,
    pub mode: String,
    pub schema_id: Option<Uuid>,
    pub clone_from_category_id: Option<Uuid>,
}

#[derive(InputObject)]
pub struct BindSchemaAttributeInput {
    pub schema_id: Uuid,
    pub attribute_id: Uuid,
    pub group_code: Option<String>,
    pub is_required: bool,
    pub is_disabled: bool,
    pub position: i32,
    /// Schema-level rule overrides applied on top of the attribute-level `validation`.
    pub validation_overrides: Option<Json<serde_json::Value>>,
    pub variant_axis_policy: Option<String>,
    pub default_variant_axis: Option<bool>,
}

#[derive(InputObject)]
pub struct BindCategoryAttributeInput {
    pub category_id: Uuid,
    pub attribute_id: Uuid,
    pub group_code: Option<String>,
    pub binding_kind: String,
    pub is_required: Option<bool>,
    pub is_disabled: bool,
    pub position: Option<i32>,
    /// Category-level rule overrides applied on top of the schema binding rules.
    pub validation_overrides: Option<Json<serde_json::Value>>,
    pub variant_axis_policy: Option<String>,
    pub default_variant_axis: Option<bool>,
}

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum ProductAttributeValueInputKind {
    Clear,
    Text,
    Integer,
    Decimal,
    Boolean,
    Date,
    Datetime,
    Select,
    Multiselect,
    Json,
}

#[derive(InputObject)]
pub struct ProductAttributeValueBatchInput {
    pub locale: String,
    pub patches: Vec<ProductAttributeValuePatchInput>,
}

#[derive(InputObject)]
pub struct ProductAttributeValuePatchInput {
    pub attribute_id: Uuid,
    pub kind: ProductAttributeValueInputKind,
    pub text: Option<String>,
    pub integer: Option<i64>,
    pub decimal: Option<String>,
    pub boolean: Option<bool>,
    pub date: Option<String>,
    pub datetime: Option<String>,
    pub option_id: Option<Uuid>,
    pub option_ids: Option<Vec<Uuid>>,
    pub json: Option<Json<serde_json::Value>>,
}

#[derive(InputObject)]
pub struct VariantAxisInputObject {
    pub attribute_id: Uuid,
    pub position: Option<i32>,
    pub allowed_option_ids: Option<Vec<Uuid>>,
}

#[derive(InputObject)]
pub struct VariantAxisValueInputObject {
    pub attribute_id: Uuid,
    pub option_id: Uuid,
}

#[derive(InputObject)]
pub struct SetVariantAxesInputObject {
    pub axes: Vec<VariantAxisInputObject>,
    pub expected_state: Option<String>,
    pub reassignments: Option<Vec<VariantAxisReassignmentInputObject>>,
}

#[derive(InputObject)]
pub struct VariantAxisReassignmentInputObject {
    pub variant_id: Uuid,
    pub axis_values: Vec<VariantAxisValueInputObject>,
}

impl From<SetVariantAxesInputObject> for rustok_product_ports::dto::SetVariantAxesInput {
    fn from(input: SetVariantAxesInputObject) -> Self {
        Self {
            axes: input
                .axes
                .into_iter()
                .map(|axis| rustok_product_ports::dto::VariantAxisInput {
                    attribute_id: axis.attribute_id,
                    position: axis.position.unwrap_or(0),
                    allowed_option_ids: axis.allowed_option_ids.unwrap_or_default(),
                })
                .collect(),
            expected_state: input.expected_state,
            reassignments: input
                .reassignments
                .unwrap_or_default()
                .into_iter()
                .map(
                    |row| rustok_product_ports::dto::VariantAxisReassignmentInput {
                        variant_id: row.variant_id,
                        axis_values: row
                            .axis_values
                            .into_iter()
                            .map(|value| rustok_product_ports::dto::VariantAxisValueInput {
                                attribute_id: value.attribute_id,
                                option_id: value.option_id,
                            })
                            .collect(),
                    },
                )
                .collect(),
        }
    }
}

#[derive(SimpleObject)]
pub struct GqlVariantAxesPreview {
    pub product_id: Uuid,
    pub product_revision: i32,
    pub state_token: String,
    pub variant_count: i32,
    pub can_apply: bool,
    pub has_changes: bool,
    pub conflicts: Vec<GqlVariantAxesConflict>,
    pub has_more_conflicts: bool,
    pub variants: Vec<GqlVariantAxesPreviewVariant>,
}

#[derive(SimpleObject)]
pub struct GqlVariantAxesConflict {
    pub kind: String,
    pub attribute_id: Option<Uuid>,
    pub option_id: Option<Uuid>,
    pub variant_ids: Vec<Uuid>,
    pub has_more_variants: bool,
}

#[derive(SimpleObject)]
pub struct GqlVariantAxesPreviewVariant {
    pub variant_id: Uuid,
    pub sku: Option<String>,
    pub current_values: Vec<GqlVariantAxisValue>,
    pub proposed_values: Vec<GqlVariantAxisValue>,
    pub changes: bool,
}

impl From<rustok_product_ports::dto::VariantAxesPreviewResponse> for GqlVariantAxesPreview {
    fn from(preview: rustok_product_ports::dto::VariantAxesPreviewResponse) -> Self {
        let values = |values: Vec<rustok_product_ports::dto::VariantAxisValueInput>| {
            values
                .into_iter()
                .map(|value| GqlVariantAxisValue {
                    attribute_id: value.attribute_id,
                    option_id: value.option_id,
                    code: None,
                    label: None,
                })
                .collect()
        };
        Self {
            product_id: preview.product_id,
            product_revision: preview.product_revision,
            state_token: preview.state_token,
            variant_count: preview.variant_count,
            can_apply: preview.can_apply,
            has_changes: preview.has_changes,
            conflicts: preview
                .conflicts
                .into_iter()
                .map(|conflict| GqlVariantAxesConflict {
                    kind: conflict.kind.as_str().to_owned(),
                    attribute_id: conflict.attribute_id,
                    option_id: conflict.option_id,
                    variant_ids: conflict.variant_ids,
                    has_more_variants: conflict.has_more_variants,
                })
                .collect(),
            has_more_conflicts: preview.has_more_conflicts,
            variants: preview
                .variants
                .into_iter()
                .map(|variant| GqlVariantAxesPreviewVariant {
                    variant_id: variant.variant_id,
                    sku: variant.sku,
                    current_values: values(variant.current_values),
                    proposed_values: values(variant.proposed_values),
                    changes: variant.changes,
                })
                .collect(),
        }
    }
}

#[derive(InputObject)]
pub struct CreateVariantInput {
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub axis_values: Option<Vec<VariantAxisValueInputObject>>,
    pub attribute_values: Option<Vec<ProductAttributeValueBatchInput>>,
    pub prices: Vec<PriceInput>,
    pub inventory_quantity: Option<i32>,
    pub inventory_policy: Option<String>,
}

#[derive(InputObject)]
pub struct PriceInput {
    pub currency_code: String,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub amount: String,
    pub compare_at_amount: Option<String>,
}

#[derive(InputObject)]
pub struct UpdateProductInput {
    pub attribute_values: Option<Vec<ProductAttributeValueBatchInput>>,
    pub translations: Option<Vec<ProductTranslationInput>>,
    /// Omitted keeps the stored value; explicit `null` clears it.
    pub seller_id: MaybeUndefined<String>,
    /// Omitted keeps the stored value; explicit `null` clears it.
    pub vendor: MaybeUndefined<String>,
    /// Omitted keeps the stored value; explicit `null` clears it.
    pub product_type: MaybeUndefined<String>,
    /// Omitted keeps the stored value; explicit `null` clears it.
    pub shipping_profile_slug: MaybeUndefined<String>,
    /// Omitted keeps the stored value; explicit `null` clears it.
    pub primary_category_id: MaybeUndefined<Uuid>,
    pub tags: Option<Vec<String>>,
    /// Optional custom fields patch — merged into existing metadata.
    pub custom_fields: Option<Json<serde_json::Value>>,
    pub status: Option<GqlProductStatus>,
    /// Full brand-binding replacement: omitted keeps the stored bindings,
    /// an explicit list re-syncs them (multiple brands require exactly one primary).
    pub brands: Option<Vec<ProductBrandInputObject>>,
    /// Predecessor revision of the document that was read.
    ///
    /// Required whenever the input changes document fields; lifecycle-only writes (`status` only)
    /// may omit it.
    pub revision: Option<i32>,
}

pub(crate) fn graphql_patch<T>(value: MaybeUndefined<T>) -> rustok_api::Patch<T> {
    match value {
        MaybeUndefined::Undefined => rustok_api::Patch::Keep,
        MaybeUndefined::Null => rustok_api::Patch::Clear,
        MaybeUndefined::Value(value) => rustok_api::Patch::Set(value),
    }
}

#[derive(InputObject)]
pub struct UpdateVariantInput {
    /// A Product gallery attachment ID. Omitted keeps the selection; null uses the product cover.
    pub image_id: MaybeUndefined<Uuid>,
    /// Omitted keeps the current value; null clears it.
    pub sku: MaybeUndefined<String>,
    pub barcode: MaybeUndefined<String>,
    pub shipping_profile_slug: MaybeUndefined<String>,
    /// Decimal string, never a floating-point number. Null clears the weight.
    pub weight: MaybeUndefined<String>,
    pub weight_unit: MaybeUndefined<String>,
    pub axis_values: Option<Vec<VariantAxisValueInputObject>>,
    pub attribute_values: Option<Vec<ProductAttributeValueBatchInput>>,
    pub prices: Option<Vec<PriceInput>>,
    pub inventory_quantity: Option<i32>,
    pub expected_inventory_quantity: Option<i32>,
    pub expected_revision: Option<String>,
    pub inventory_policy: Option<String>,
}

#[derive(InputObject)]
pub struct AddProductImageInput {
    pub media_id: Uuid,
    pub position: Option<i32>,
    pub alt_text: Option<String>,
    pub locale: Option<String>,
}

#[derive(InputObject)]
pub struct UpdateProductImageInput {
    pub position: Option<i32>,
    pub alt_text: Option<String>,
    pub locale: Option<String>,
}

#[derive(InputObject)]
pub struct ProductsFilter {
    pub status: Option<GqlProductStatus>,
    pub vendor: Option<String>,
    pub search: Option<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct StorefrontProductsFilter {
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub search: Option<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct StorefrontContextFilter {
    pub cart_id: Option<Uuid>,
    pub region_id: Option<Uuid>,
    pub country_code: Option<String>,
    pub locale: Option<String>,
    pub currency_code: Option<String>,
}

#[derive(InputObject)]
pub struct OrdersFilter {
    pub status: Option<String>,
    pub customer_id: Option<Uuid>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct PaymentCollectionsFilter {
    pub status: Option<String>,
    pub order_id: Option<Uuid>,
    pub cart_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct StorefrontReturnsFilter {
    pub status: Option<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct StorefrontRefundsFilter {
    pub status: Option<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct StorefrontOrderChangesFilter {
    pub status: Option<String>,
    pub change_type: Option<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct RefundsFilter {
    pub payment_collection_id: Option<Uuid>,
    pub order_id: Option<Uuid>,
    pub status: Option<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct OrderChangesFilter {
    pub order_id: Option<Uuid>,
    pub status: Option<String>,
    pub change_type: Option<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct OrderReturnsFilter {
    pub order_id: Option<Uuid>,
    pub status: Option<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct FulfillmentsFilter {
    pub status: Option<String>,
    pub order_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct ShippingOptionsFilter {
    pub active: Option<bool>,
    pub currency_code: Option<String>,
    pub provider_id: Option<String>,
    pub search: Option<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct ShippingProfilesFilter {
    pub active: Option<bool>,
    pub search: Option<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject)]
pub struct MarkPaidOrderInput {
    pub payment_id: String,
    pub payment_method: String,
}

#[derive(InputObject)]
pub struct ShipOrderInput {
    pub tracking_number: String,
    pub carrier: String,
}

#[derive(InputObject)]
pub struct DeliverOrderInput {
    pub delivered_signature: Option<String>,
}

#[derive(InputObject)]
pub struct CancelOrderInput {
    pub reason: Option<String>,
}

#[derive(InputObject)]
pub struct CreateOrderChangeInputObject {
    pub change_type: String,
    pub description: Option<String>,
    pub preview: String,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct ExchangeDifferenceRefundInputObject {
    pub amount: String,
    pub reason: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct ApplyOrderChangeInputObject {
    pub metadata: Option<String>,
    pub difference_refund: Option<ExchangeDifferenceRefundInputObject>,
}

#[derive(InputObject)]
pub struct CancelOrderChangeInputObject {
    pub reason: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CreateOrderReturnInputObject {
    pub reason: Option<String>,
    pub note: Option<String>,
    pub items: Option<Vec<CreateOrderReturnItemInputObject>>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CreateOrderReturnItemInputObject {
    pub line_item_id: Uuid,
    pub quantity: i32,
    pub reason: Option<String>,
    pub note: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CompleteOrderReturnInputObject {
    pub resolution_type: Option<String>,
    pub refund_id: Option<Uuid>,
    pub order_change_id: Option<Uuid>,
    pub refund: Option<CompleteOrderReturnRefundInputObject>,
    pub exchange: Option<CompleteOrderReturnExchangeInputObject>,
    pub claim: Option<CompleteOrderReturnClaimInputObject>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CompleteOrderReturnRefundInputObject {
    pub payment_collection_id: Option<Uuid>,
    pub amount: String,
    pub reason: Option<String>,
    pub metadata: Option<String>,
    pub complete: Option<bool>,
}

#[derive(InputObject)]
pub struct CompleteOrderReturnExchangeInputObject {
    pub description: Option<String>,
    pub preview: String,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CompleteOrderReturnClaimInputObject {
    pub description: Option<String>,
    pub preview: String,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CreateReturnDecisionInputObject {
    pub return_request: CreateOrderReturnInputObject,
    pub decision: ReturnDecisionInputObject,
}

#[derive(InputObject)]
pub struct ReturnDecisionInputObject {
    pub action: String,
    pub refund: Option<ReturnRefundDecisionInputObject>,
    pub exchange: Option<ReturnExchangeDecisionInputObject>,
    pub claim: Option<ReturnClaimDecisionInputObject>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct ReturnRefundDecisionInputObject {
    pub payment_collection_id: Option<Uuid>,
    pub amount: Option<String>,
    pub reason: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct ReturnExchangeDecisionInputObject {
    pub description: Option<String>,
    pub preview: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct ReturnClaimDecisionInputObject {
    pub description: Option<String>,
    pub preview: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CancelOrderReturnInputObject {
    pub reason: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct AuthorizePaymentCollectionInput {
    pub provider_id: Option<String>,
    pub provider_payment_id: Option<String>,
    pub amount: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CapturePaymentCollectionInput {
    pub amount: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CancelPaymentCollectionInput {
    pub reason: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CreateRefundInputObject {
    pub amount: String,
    pub reason: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CompleteRefundInputObject {
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CancelRefundInputObject {
    pub reason: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CreateStorefrontPaymentCollectionInput {
    pub cart_id: Uuid,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct CompleteStorefrontCheckoutInput {
    pub cart_id: Uuid,
    pub shipping_option_id: Option<Uuid>,
    pub shipping_selections: Option<Vec<StorefrontShippingSelectionInput>>,
    pub region_id: Option<Uuid>,
    pub country_code: Option<String>,
    pub locale: Option<String>,
    pub create_fulfillment: Option<bool>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct UpdateAdminPricingVariantPriceInput {
    pub currency_code: String,
    pub amount: String,
    pub compare_at_amount: Option<String>,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub min_quantity: Option<i32>,
    pub max_quantity: Option<i32>,
}

#[derive(InputObject)]
pub struct AdminPricingVariantDiscountInput {
    pub currency_code: String,
    pub discount_percent: String,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
}

#[derive(InputObject)]
pub struct UpdateAdminPricingPriceListRuleInput {
    pub adjustment_percent: Option<String>,
}

#[derive(InputObject)]
pub struct UpdateAdminPricingPriceListScopeInput {
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
}

#[derive(InputObject)]
pub struct CreateStorefrontCartInput {
    pub email: Option<String>,
    pub currency_code: Option<String>,
    pub region_id: Option<Uuid>,
    pub country_code: Option<String>,
    pub locale: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
pub struct AddStorefrontCartLineItemInput {
    pub variant_id: Uuid,
    /// Refuse if the SKU no longer belongs to the Product the buyer selected.
    pub expected_product_id: Option<Uuid>,
    pub quantity: i32,
    pub metadata: Option<String>,
    /// An observation/precondition, never an amount or customer price-list eligibility.
    pub expected_context: Option<StorefrontCartPricingContextInput>,
    pub expected_locale: Option<String>,
}

#[derive(InputObject)]
pub struct StorefrontCartPricingContextInput {
    pub currency_code: String,
    pub region_id: Option<Uuid>,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub quantity: i32,
}

impl From<StorefrontCartPricingContextInput> for rustok_pricing_ports::PriceResolutionContext {
    fn from(value: StorefrontCartPricingContextInput) -> Self {
        Self {
            currency_code: value.currency_code,
            region_id: value.region_id,
            price_list_id: value.price_list_id,
            channel_id: value.channel_id,
            channel_slug: value.channel_slug,
            quantity: Some(value.quantity),
        }
    }
}

#[derive(InputObject)]
pub struct UpdateStorefrontCartLineItemInput {
    pub quantity: i32,
}

#[derive(InputObject)]
pub struct UpdateStorefrontCartContextInput {
    pub email: MaybeUndefined<String>,
    pub region_id: MaybeUndefined<Uuid>,
    pub country_code: MaybeUndefined<String>,
    pub locale: MaybeUndefined<String>,
    pub selected_shipping_option_id: MaybeUndefined<Uuid>,
    pub shipping_selections: MaybeUndefined<Vec<StorefrontShippingSelectionInput>>,
}

#[derive(InputObject)]
pub struct StorefrontShippingSelectionInput {
    pub shipping_profile_slug: String,
    pub seller_id: Option<String>,
    pub selected_shipping_option_id: Option<Uuid>,
}

#[derive(InputObject)]
#[graphql(name = "CreateFulfillmentItemInput")]
pub struct CreateFulfillmentItemInputObject {
    pub order_line_item_id: Uuid,
    pub quantity: i32,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "CreateFulfillmentInput")]
pub struct CreateFulfillmentInputObject {
    pub order_id: Uuid,
    pub shipping_option_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    pub carrier: Option<String>,
    pub tracking_number: Option<String>,
    pub items: Vec<CreateFulfillmentItemInputObject>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "FulfillmentItemQuantityInput")]
pub struct FulfillmentItemQuantityInputObject {
    pub fulfillment_item_id: Uuid,
    pub quantity: i32,
}

#[derive(InputObject)]
#[graphql(name = "ShipFulfillmentInput")]
pub struct ShipFulfillmentInputObject {
    pub carrier: String,
    pub tracking_number: String,
    pub items: Option<Vec<FulfillmentItemQuantityInputObject>>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "DeliverFulfillmentInput")]
pub struct DeliverFulfillmentInputObject {
    pub delivered_note: Option<String>,
    pub items: Option<Vec<FulfillmentItemQuantityInputObject>>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "ReopenFulfillmentInput")]
pub struct ReopenFulfillmentInputObject {
    pub items: Option<Vec<FulfillmentItemQuantityInputObject>>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "ReshipFulfillmentInput")]
pub struct ReshipFulfillmentInputObject {
    pub carrier: String,
    pub tracking_number: String,
    pub items: Option<Vec<FulfillmentItemQuantityInputObject>>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "CancelFulfillmentInput")]
pub struct CancelFulfillmentInputObject {
    pub reason: Option<String>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "ShippingOptionTranslationInput")]
pub struct ShippingOptionTranslationInput {
    pub locale: String,
    pub name: String,
}

#[derive(InputObject)]
#[graphql(name = "CreateShippingOptionInput")]
pub struct CreateShippingOptionInputObject {
    pub translations: Vec<ShippingOptionTranslationInput>,
    pub currency_code: String,
    pub amount: String,
    pub provider_id: Option<String>,
    pub allowed_shipping_profile_slugs: Option<Vec<String>>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "UpdateShippingOptionInput")]
pub struct UpdateShippingOptionInputObject {
    pub translations: Option<Vec<ShippingOptionTranslationInput>>,
    pub expected_translation_revision: Option<String>,
    pub currency_code: Option<String>,
    pub amount: Option<String>,
    pub provider_id: Option<String>,
    pub allowed_shipping_profile_slugs: Option<Vec<String>>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "ShippingProfileTranslationInput")]
pub struct ShippingProfileTranslationInput {
    pub locale: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "CreateShippingProfileInput")]
pub struct CreateShippingProfileInputObject {
    pub slug: String,
    pub translations: Vec<ShippingProfileTranslationInput>,
    pub metadata: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "UpdateShippingProfileInput")]
pub struct UpdateShippingProfileInputObject {
    pub slug: Option<String>,
    pub translations: Option<Vec<ShippingProfileTranslationInput>>,
    pub metadata: Option<String>,
}

impl From<dto::ProductResponse> for GqlProduct {
    fn from(product: dto::ProductResponse) -> Self {
        let custom_fields = if product.metadata.is_null()
            || product
                .metadata
                .as_object()
                .is_some_and(|fields| fields.is_empty())
        {
            None
        } else {
            Some(Json(product.metadata))
        };
        Self {
            id: product.id,
            storefront_brand_locale: None,
            status: product.status.into(),
            seller_id: product.seller_id,
            vendor: product.vendor,
            product_type: product.product_type,
            fulfillment_requirement: match product.fulfillment_requirement {
                rustok_product_ports::ProductFulfillmentRequirement::Digital => {
                    GqlFulfillmentRequirement::Digital
                }
                rustok_product_ports::ProductFulfillmentRequirement::Physical => {
                    GqlFulfillmentRequirement::Physical
                }
            },
            shipping_profile_slug: product.shipping_profile_slug,
            primary_category_id: product.primary_category_id,
            tags: product.tags,
            catalog_tags: Vec::new(),
            custom_fields,
            created_at: product.created_at.to_rfc3339(),
            updated_at: product.updated_at.to_rfc3339(),
            published_at: product.published_at.map(|value| value.to_rfc3339()),
            revision: product.revision,
            translations: product
                .translations
                .into_iter()
                .map(GqlProductTranslation::from)
                .collect(),
            variant_axes: product
                .variant_axes
                .into_iter()
                .map(GqlVariantAxisConfig::from)
                .collect(),
            variants: product.variants.into_iter().map(GqlVariant::from).collect(),
            brands: product
                .brands
                .into_iter()
                .map(GqlProductBrand::from)
                .collect(),
            images: product
                .images
                .into_iter()
                .map(GqlProductImage::from)
                .collect(),
            attributes: product
                .storefront_attributes
                .into_iter()
                .map(GqlStorefrontProductAttribute::from)
                .collect(),
        }
    }
}

impl From<dto::StorefrontProductAttributeResponse> for GqlStorefrontProductAttribute {
    fn from(attribute: dto::StorefrontProductAttributeResponse) -> Self {
        Self {
            code: attribute.code,
            label: attribute.label,
            value_type: attribute.value_type,
            is_localized: attribute.is_localized,
            values: attribute
                .values
                .into_iter()
                .map(GqlStorefrontProductAttributeValue::from)
                .collect(),
        }
    }
}

impl From<dto::StorefrontProductAttributeValueResponse> for GqlStorefrontProductAttributeValue {
    fn from(value: dto::StorefrontProductAttributeValueResponse) -> Self {
        Self { text: value.text }
    }
}

impl From<dto::ProductTranslationResponse> for GqlProductTranslation {
    fn from(translation: dto::ProductTranslationResponse) -> Self {
        Self {
            locale: translation.locale,
            title: translation.title,
            handle: translation.handle,
            description: translation.description,
            meta_title: translation.meta_title,
            meta_description: translation.meta_description,
        }
    }
}

impl From<dto::VariantAxisConfigResponse> for GqlVariantAxisConfig {
    fn from(axis: dto::VariantAxisConfigResponse) -> Self {
        Self {
            id: axis.id,
            attribute_id: axis.attribute_id,
            code: axis.code,
            name: axis.name,
            position: axis.position,
            allowed_values: axis
                .allowed_values
                .into_iter()
                .map(GqlAxisAllowedValue::from)
                .collect(),
        }
    }
}

impl From<dto::AxisAllowedValueResponse> for GqlAxisAllowedValue {
    fn from(val: dto::AxisAllowedValueResponse) -> Self {
        Self {
            option_id: val.option_id,
            value: val.value,
            position: val.position,
        }
    }
}

impl From<dto::VariantAxisValueResponse> for GqlVariantAxisValue {
    fn from(val: dto::VariantAxisValueResponse) -> Self {
        Self {
            attribute_id: val.attribute_id,
            option_id: val.option_id,
            code: val.code,
            label: val.label,
        }
    }
}

impl From<rustok_product_ports::ProductAttributeListRecord> for GqlProductAttributeSummary {
    fn from(value: rustok_product_ports::ProductAttributeListRecord) -> Self {
        Self {
            id: value.id,
            code: value.code,
            value_type: value.value_type.as_str().to_string(),
            scope: value.scope,
            is_localized: value.is_localized,
            is_filterable: value.is_filterable,
            is_searchable: value.is_searchable,
            is_sortable: value.is_sortable,
            show_on_storefront: value.show_on_storefront,
            label: value.label,
        }
    }
}

impl From<rustok_product_ports::ProductAttributeValueRecord> for GqlProductAttributeValue {
    fn from(record: rustok_product_ports::ProductAttributeValueRecord) -> Self {
        use rustok_product_ports::ProductAttributeValue;

        let mut output = Self {
            attribute_id: record.attribute_id,
            kind: "unset".to_string(),
            text: None,
            integer: None,
            decimal: None,
            boolean: None,
            date: None,
            datetime: None,
            option_id: None,
            option_ids: None,
            json: None,
            detached: record.detached,
        };
        match record.value {
            None => output.kind = "unset".to_string(),
            Some(ProductAttributeValue::Text(value)) => {
                output.kind = "text".to_string();
                output.text = Some(value);
            }
            Some(ProductAttributeValue::Integer(value)) => {
                output.kind = "integer".to_string();
                output.integer = Some(value);
            }
            Some(ProductAttributeValue::Decimal(value)) => {
                output.kind = "decimal".to_string();
                output.decimal = Some(value.to_string());
            }
            Some(ProductAttributeValue::Boolean(value)) => {
                output.kind = "boolean".to_string();
                output.boolean = Some(value);
            }
            Some(ProductAttributeValue::Date(value)) => {
                output.kind = "date".to_string();
                output.date = Some(value.to_string());
            }
            Some(ProductAttributeValue::Datetime(value)) => {
                output.kind = "datetime".to_string();
                output.datetime = Some(value.to_rfc3339());
            }
            Some(ProductAttributeValue::Select(value)) => {
                output.kind = "select".to_string();
                output.option_id = Some(value);
            }
            Some(ProductAttributeValue::Multiselect(value)) => {
                output.kind = "multiselect".to_string();
                output.option_ids = Some(value);
            }
            Some(ProductAttributeValue::Json(value)) => {
                output.kind = "json".to_string();
                output.json = Some(Json(value));
            }
        }
        output
    }
}

impl From<rustok_product_ports::CatalogCategoryListRecord> for GqlCatalogCategorySummary {
    fn from(value: rustok_product_ports::CatalogCategoryListRecord) -> Self {
        Self {
            id: value.id,
            parent_id: value.parent_id,
            code: value.code,
            slug: value.slug,
            path: value.path,
            kind: value.kind.as_str().to_string(),
            name: value.name,
        }
    }
}

impl From<rustok_product_ports::ProductAttributeSchemaListRecord>
    for GqlProductAttributeSchemaSummary
{
    fn from(value: rustok_product_ports::ProductAttributeSchemaListRecord) -> Self {
        Self {
            id: value.id,
            code: value.code,
            name: value.name,
        }
    }
}

impl From<dto::VariantResponse> for GqlVariant {
    fn from(variant: dto::VariantResponse) -> Self {
        Self {
            id: variant.id,
            image_id: variant.image_id,
            revision: variant.revision,
            weight: variant.weight.map(|value| value.to_string()),
            weight_unit: variant.weight_unit,
            sku: variant.sku,
            barcode: variant.barcode,
            shipping_profile_slug: variant.shipping_profile_slug,
            title: variant.title,
            combination_identity: variant.combination_identity,
            axis_values: variant
                .axis_values
                .into_iter()
                .map(GqlVariantAxisValue::from)
                .collect(),
            prices: variant.prices.into_iter().map(GqlPrice::from).collect(),
            inventory_quantity: variant.inventory_quantity,
            inventory_policy: variant.inventory_policy,
            in_stock: variant.in_stock,
        }
    }
}

impl From<dto::PriceResponse> for GqlPrice {
    fn from(price: dto::PriceResponse) -> Self {
        Self {
            currency_code: price.currency_code,
            amount: price.amount.to_string(),
            compare_at_amount: price.compare_at_amount.map(|value| value.to_string()),
            on_sale: price.on_sale,
        }
    }
}

impl From<rustok_product_ports::StorefrontProductListImage> for GqlProductListImage {
    fn from(image: rustok_product_ports::StorefrontProductListImage) -> Self {
        Self {
            media_id: image.media_id,
            url: image.url,
            alt_text: image.alt_text,
            position: image.position,
        }
    }
}

impl From<rustok_product_ports::StorefrontProductListPrice> for GqlProductListPrice {
    fn from(price: rustok_product_ports::StorefrontProductListPrice) -> Self {
        Self {
            currency_code: price.currency_code,
            amount: price.amount.to_string(),
            compare_at_amount: price.compare_at_amount.map(|value| value.to_string()),
            on_sale: price.on_sale,
        }
    }
}

impl From<dto::ProductImageResponse> for GqlProductImage {
    fn from(image: dto::ProductImageResponse) -> Self {
        Self {
            id: image.id,
            media_id: image.media_id,
            url: image.url,
            alt_text: image.alt_text,
            position: image.position,
            translations: image
                .translations
                .into_iter()
                .map(GqlProductImageTranslation::from)
                .collect(),
        }
    }
}

impl From<dto::ProductImageTranslationResponse> for GqlProductImageTranslation {
    fn from(translation: dto::ProductImageTranslationResponse) -> Self {
        Self {
            locale: translation.locale,
            alt_text: translation.alt_text,
        }
    }
}

impl From<crate::controllers::admin::AdminOrderDetailResponse> for GqlAdminOrderDetail {
    fn from(value: crate::controllers::admin::AdminOrderDetailResponse) -> Self {
        Self {
            order: value.order.into(),
            payment_collection: value.payment_collection.map(Into::into),
            fulfillment: value.fulfillment.map(Into::into),
        }
    }
}

impl From<rustok_customer_ports::CustomerResponse> for GqlCustomer {
    fn from(value: rustok_customer_ports::CustomerResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            user_id: value.user_id,
            email: value.email,
            first_name: value.first_name,
            last_name: value.last_name,
            phone: value.phone,
            locale: value.locale,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
        }
    }
}

impl From<dto::RegionResponse> for GqlRegion {
    fn from(value: dto::RegionResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            name: value.name,
            currency_code: value.currency_code,
            tax_provider_id: value.tax_provider_id,
            tax_rate: value.tax_rate.to_string(),
            tax_included: value.tax_included,
            country_tax_policies: value
                .country_tax_policies
                .into_iter()
                .map(|policy| GqlRegionCountryTaxPolicy {
                    country_code: policy.country_code,
                    tax_rate: policy.tax_rate.to_string(),
                    tax_included: policy.tax_included,
                })
                .collect(),
            countries: value.countries,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
            requested_locale: value.requested_locale,
            effective_locale: value.effective_locale,
            available_locales: value.available_locales,
            translations: value
                .translations
                .into_iter()
                .map(|translation| GqlRegionTranslation {
                    locale: translation.locale,
                    name: translation.name,
                })
                .collect(),
        }
    }
}

impl From<dto::ShippingOptionResponse> for GqlShippingOption {
    fn from(value: dto::ShippingOptionResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            name: value.name,
            currency_code: value.currency_code,
            amount: value.amount.to_string(),
            provider_id: value.provider_id,
            active: value.active,
            allowed_shipping_profile_slugs: value.allowed_shipping_profile_slugs,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
            requested_locale: value.requested_locale,
            effective_locale: value.effective_locale,
            available_locales: value.available_locales,
            translation_revision: value.translation_revision,
            translations: value
                .translations
                .into_iter()
                .map(|translation| GqlShippingOptionTranslation {
                    locale: translation.locale,
                    name: translation.name,
                })
                .collect(),
        }
    }
}

impl From<dto::ShippingProfileResponse> for GqlShippingProfile {
    fn from(value: dto::ShippingProfileResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            slug: value.slug,
            name: value.name,
            description: value.description,
            active: value.active,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
            requested_locale: value.requested_locale,
            effective_locale: value.effective_locale,
            available_locales: value.available_locales,
            translations: value
                .translations
                .into_iter()
                .map(|translation| GqlShippingProfileTranslation {
                    locale: translation.locale,
                    name: translation.name,
                    description: translation.description,
                })
                .collect(),
        }
    }
}

impl From<dto::StoreContextResponse> for GqlStoreContext {
    fn from(value: dto::StoreContextResponse) -> Self {
        Self {
            region: value.region.map(Into::into),
            locale: value.locale,
            default_locale: value.default_locale,
            available_locales: value.available_locales,
            currency_code: value.currency_code,
        }
    }
}

impl From<rustok_channel_ports::ActiveChannelOption> for GqlPricingChannelOption {
    fn from(value: rustok_channel_ports::ActiveChannelOption) -> Self {
        Self {
            id: value.id,
            slug: value.slug,
            name: value.name,
            is_active: true,
            is_default: value.is_default,
            status: "active".into(),
        }
    }
}

impl From<rustok_pricing_ports::ActivePriceListOption> for GqlActivePriceListOption {
    fn from(value: rustok_pricing_ports::ActivePriceListOption) -> Self {
        Self {
            id: value.id,
            name: value.name,
            list_type: value.list_type,
            channel_id: value.channel_id,
            channel_slug: value.channel_slug,
            rule_kind: value.rule_kind,
            adjustment_percent: value
                .adjustment_percent
                .map(|item| item.normalize().to_string()),
        }
    }
}

impl From<rustok_pricing_ports::ActivePriceListProjectionSnapshot> for GqlActivePriceListOption {
    fn from(value: rustok_pricing_ports::ActivePriceListProjectionSnapshot) -> Self {
        Self {
            id: value.price_list_id,
            name: value.title,
            list_type: value.list_type,
            channel_id: value.channel_id,
            channel_slug: value.channel_slug,
            rule_kind: value.rule_kind,
            adjustment_percent: value
                .adjustment_percent
                .map(|item| item.normalize().to_string()),
        }
    }
}

impl From<rustok_pricing_ports::ResolvedPrice> for GqlPricingEffectivePrice {
    fn from(value: rustok_pricing_ports::ResolvedPrice) -> Self {
        Self {
            source: value.source.into(),
            currency_code: value.currency_code,
            amount: value.amount.normalize().to_string(),
            compare_at_amount: value
                .compare_at_amount
                .map(|item| item.normalize().to_string()),
            discount_percent: value
                .discount_percent
                .map(|item| item.normalize().to_string()),
            on_sale: value.on_sale,
            region_id: value.region_id,
            price_list_id: value.price_list_id,
            channel_id: value.channel_id,
            channel_slug: value.channel_slug,
            min_quantity: value.min_quantity,
            max_quantity: value.max_quantity,
        }
    }
}

impl From<rustok_pricing_ports::AdminPricingPrice> for GqlPricingPrice {
    fn from(value: rustok_pricing_ports::AdminPricingPrice) -> Self {
        Self {
            currency_code: value.currency_code,
            amount: value.amount.normalize().to_string(),
            compare_at_amount: value
                .compare_at_amount
                .map(|item| item.normalize().to_string()),
            discount_percent: value
                .discount_percent
                .map(|item| item.normalize().to_string()),
            on_sale: value.on_sale,
            price_list_id: value.price_list_id,
            channel_id: value.channel_id,
            channel_slug: value.channel_slug,
            min_quantity: value.min_quantity,
            max_quantity: value.max_quantity,
        }
    }
}

impl From<rustok_pricing_ports::StorefrontPricingPrice> for GqlPricingPrice {
    fn from(value: rustok_pricing_ports::StorefrontPricingPrice) -> Self {
        Self {
            currency_code: value.currency_code,
            amount: value.amount.normalize().to_string(),
            compare_at_amount: value
                .compare_at_amount
                .map(|item| item.normalize().to_string()),
            discount_percent: value
                .discount_percent
                .map(|item| item.normalize().to_string()),
            on_sale: value.on_sale,
            price_list_id: None,
            channel_id: None,
            channel_slug: None,
            min_quantity: None,
            max_quantity: None,
        }
    }
}

impl From<rustok_pricing_ports::AdminPricingVariant> for GqlPricingVariant {
    fn from(value: rustok_pricing_ports::AdminPricingVariant) -> Self {
        Self {
            id: value.id,
            sku: value.sku,
            barcode: value.barcode,
            shipping_profile_slug: value.shipping_profile_slug,
            title: value.title,
            combination_identity: value.combination_identity,
            prices: value.prices.into_iter().map(Into::into).collect(),
            effective_price: None,
        }
    }
}

impl From<rustok_pricing_ports::StorefrontPricingVariant> for GqlPricingVariant {
    fn from(value: rustok_pricing_ports::StorefrontPricingVariant) -> Self {
        Self {
            id: value.id,
            sku: value.sku,
            barcode: None,
            shipping_profile_slug: None,
            title: value.title,
            combination_identity: None,
            prices: value.prices.into_iter().map(Into::into).collect(),
            effective_price: None,
        }
    }
}

impl From<rustok_pricing_ports::AdminPricingProductTranslation> for GqlProductTranslation {
    fn from(value: rustok_pricing_ports::AdminPricingProductTranslation) -> Self {
        Self {
            locale: value.locale,
            title: value.title,
            handle: value.handle,
            description: value.description,
            meta_title: None,
            meta_description: None,
        }
    }
}

impl From<rustok_pricing_ports::StorefrontPricingProductTranslation> for GqlProductTranslation {
    fn from(value: rustok_pricing_ports::StorefrontPricingProductTranslation) -> Self {
        Self {
            locale: value.locale,
            title: value.title,
            handle: value.handle,
            description: value.description,
            meta_title: None,
            meta_description: None,
        }
    }
}

impl From<rustok_pricing_ports::AdminPricingProductDetail> for GqlPricingProductDetail {
    fn from(value: rustok_pricing_ports::AdminPricingProductDetail) -> Self {
        Self {
            resolution_context: None,
            resolved_at: None,
            id: value.id,
            status: value.status.to_string(),
            seller_id: value.seller_id,
            vendor: value.vendor,
            product_type: value.product_type,
            shipping_profile_slug: value.shipping_profile_slug,
            created_at: Some(value.created_at.to_rfc3339()),
            updated_at: Some(value.updated_at.to_rfc3339()),
            published_at: value.published_at.map(|item| item.to_rfc3339()),
            translations: value.translations.into_iter().map(Into::into).collect(),
            variants: value.variants.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<rustok_pricing_ports::StorefrontPricingProductDetail> for GqlPricingProductDetail {
    fn from(value: rustok_pricing_ports::StorefrontPricingProductDetail) -> Self {
        Self {
            resolution_context: None,
            resolved_at: None,
            id: value.id,
            status: value.status.to_string(),
            seller_id: value.seller_id,
            vendor: value.vendor,
            product_type: value.product_type,
            shipping_profile_slug: None,
            created_at: None,
            updated_at: None,
            published_at: value.published_at.map(|item| item.to_rfc3339()),
            translations: value.translations.into_iter().map(Into::into).collect(),
            variants: value.variants.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<rustok_pricing_ports::PriceAdjustmentPreview> for GqlPricingAdjustmentPreview {
    fn from(value: rustok_pricing_ports::PriceAdjustmentPreview) -> Self {
        Self {
            kind: match value.kind {
                rustok_pricing_ports::PriceAdjustmentKind::PercentageDiscount => {
                    "percentage_discount".to_string()
                }
            },
            currency_code: value.currency_code,
            current_amount: value.current_amount.normalize().to_string(),
            base_amount: value.base_amount.normalize().to_string(),
            adjustment_percent: value.adjustment_percent.normalize().to_string(),
            adjusted_amount: value.adjusted_amount.normalize().to_string(),
            compare_at_amount: value
                .compare_at_amount
                .map(|item| item.normalize().to_string()),
            price_list_id: value.price_list_id,
            channel_id: value.channel_id,
            channel_slug: value.channel_slug,
        }
    }
}

impl From<dto::CartResponse> for GqlCart {
    fn from(value: dto::CartResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            channel_id: value.channel_id,
            channel_slug: value.channel_slug,
            customer_id: value.customer_id,
            email: value.email,
            region_id: value.region_id,
            country_code: value.country_code,
            locale_code: value.locale_code,
            selected_shipping_option_id: value.selected_shipping_option_id,
            status: value.status,
            currency_code: value.currency_code,
            subtotal_amount: value.subtotal_amount.to_string(),
            adjustment_total: value.adjustment_total.to_string(),
            shipping_total: value.shipping_total.to_string(),
            total_amount: value.total_amount.to_string(),
            tax_total: value.tax_total.to_string(),
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
            completed_at: value.completed_at.map(|value| value.to_rfc3339()),
            line_items: value.line_items.into_iter().map(Into::into).collect(),
            adjustments: value.adjustments.into_iter().map(Into::into).collect(),
            tax_lines: value.tax_lines.into_iter().map(Into::into).collect(),
            delivery_groups: value.delivery_groups.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<dto::CartLineItemResponse> for GqlCartLineItem {
    fn from(value: dto::CartLineItemResponse) -> Self {
        Self {
            id: value.id,
            cart_id: value.cart_id,
            product_id: value.product_id,
            variant_id: value.variant_id,
            fulfillment_requirement: match value.fulfillment_requirement {
                dto::CartLineFulfillmentRequirement::Digital => {
                    GqlCartFulfillmentRequirement::Digital
                }
                dto::CartLineFulfillmentRequirement::Physical => {
                    GqlCartFulfillmentRequirement::Physical
                }
            },
            shipping_profile_slug: value.shipping_profile_slug,
            seller_id: value.seller_id,
            sku: value.sku,
            title: value.title,
            quantity: value.quantity,
            unit_price: value.unit_price.to_string(),
            total_price: value.total_price.to_string(),
            currency_code: value.currency_code,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
        }
    }
}

impl From<dto::CartAdjustmentResponse> for GqlCartAdjustment {
    fn from(value: dto::CartAdjustmentResponse) -> Self {
        Self {
            id: value.id,
            cart_id: value.cart_id,
            line_item_id: value.line_item_id,
            source_type: value.source_type,
            source_id: value.source_id,
            amount: value.amount.to_string(),
            currency_code: value.currency_code,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
        }
    }
}

impl From<dto::CartTaxLineResponse> for GqlCartTaxLine {
    fn from(value: dto::CartTaxLineResponse) -> Self {
        Self {
            id: value.id,
            cart_id: value.cart_id,
            line_item_id: value.line_item_id,
            shipping_option_id: value.shipping_option_id,
            description: value.description,
            provider_id: value.provider_id,
            rate: value.rate.to_string(),
            amount: value.amount.to_string(),
            currency_code: value.currency_code,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
        }
    }
}

impl From<dto::CartDeliveryGroupResponse> for GqlCartDeliveryGroup {
    fn from(value: dto::CartDeliveryGroupResponse) -> Self {
        Self {
            shipping_profile_slug: value.shipping_profile_slug,
            seller_id: value.seller_id,
            line_item_ids: value.line_item_ids,
            selected_shipping_option_id: value.selected_shipping_option_id,
            available_shipping_options: value
                .available_shipping_options
                .into_iter()
                .map(Into::into)
                .collect(),
        }
    }
}

impl From<dto::CartShippingOptionSummary> for GqlCartShippingOptionSummary {
    fn from(value: dto::CartShippingOptionSummary) -> Self {
        Self {
            id: value.id,
            name: value.name,
            currency_code: value.currency_code,
            amount: value.amount.to_string(),
            provider_id: value.provider_id,
            active: value.active,
            metadata: value.metadata.to_string(),
        }
    }
}

impl From<dto::CompleteCheckoutResponse> for GqlCompleteCheckout {
    fn from(value: dto::CompleteCheckoutResponse) -> Self {
        Self {
            cart: value.cart.into(),
            order: value.order.into(),
            payment_collection: value.payment_collection.into(),
            fulfillment: value.fulfillment.map(Into::into),
            fulfillments: value.fulfillments.into_iter().map(Into::into).collect(),
            context: value.context.into(),
        }
    }
}

impl From<crate::controllers::store::StoreCartResponse> for GqlStoreCart {
    fn from(value: crate::controllers::store::StoreCartResponse) -> Self {
        Self {
            cart: value.cart.into(),
            context: value.context.into(),
        }
    }
}

impl From<dto::OrderResponse> for GqlOrder {
    fn from(order: dto::OrderResponse) -> Self {
        Self {
            id: order.id,
            tenant_id: order.tenant_id,
            channel_id: order.channel_id,
            channel_slug: order.channel_slug,
            customer_id: order.customer_id,
            status: order.status,
            currency_code: order.currency_code,
            subtotal_amount: order.subtotal_amount.to_string(),
            adjustment_total: order.adjustment_total.to_string(),
            shipping_total: order.shipping_total.to_string(),
            total_amount: order.total_amount.to_string(),
            tax_total: order.tax_total.to_string(),
            tax_included: order.tax_included,
            metadata: order.metadata.to_string(),
            payment_id: order.payment_id,
            payment_method: order.payment_method,
            tracking_number: order.tracking_number,
            carrier: order.carrier,
            cancellation_reason: order.cancellation_reason,
            delivered_signature: order.delivered_signature,
            created_at: order.created_at.to_rfc3339(),
            updated_at: order.updated_at.to_rfc3339(),
            confirmed_at: order.confirmed_at.map(|value| value.to_rfc3339()),
            paid_at: order.paid_at.map(|value| value.to_rfc3339()),
            shipped_at: order.shipped_at.map(|value| value.to_rfc3339()),
            delivered_at: order.delivered_at.map(|value| value.to_rfc3339()),
            cancelled_at: order.cancelled_at.map(|value| value.to_rfc3339()),
            line_items: order.line_items.into_iter().map(Into::into).collect(),
            adjustments: order.adjustments.into_iter().map(Into::into).collect(),
            tax_lines: order.tax_lines.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<dto::OrderLineItemResponse> for GqlOrderLineItem {
    fn from(item: dto::OrderLineItemResponse) -> Self {
        Self {
            id: item.id,
            order_id: item.order_id,
            product_id: item.product_id,
            variant_id: item.variant_id,
            fulfillment_requirement: match item.fulfillment_requirement {
                dto::OrderLineFulfillmentRequirement::Digital => {
                    GqlOrderFulfillmentRequirement::Digital
                }
                dto::OrderLineFulfillmentRequirement::Physical => {
                    GqlOrderFulfillmentRequirement::Physical
                }
            },
            shipping_profile_slug: item.shipping_profile_slug,
            seller_id: item.seller_id,
            sku: item.sku,
            title: item.title,
            quantity: item.quantity,
            unit_price: item.unit_price.to_string(),
            total_price: item.total_price.to_string(),
            currency_code: item.currency_code,
            metadata: item.metadata.to_string(),
            created_at: item.created_at.to_rfc3339(),
        }
    }
}

impl From<dto::OrderAdjustmentResponse> for GqlOrderAdjustment {
    fn from(item: dto::OrderAdjustmentResponse) -> Self {
        Self {
            id: item.id,
            order_id: item.order_id,
            line_item_id: item.line_item_id,
            source_type: item.source_type,
            source_id: item.source_id,
            amount: item.amount.to_string(),
            currency_code: item.currency_code,
            metadata: item.metadata.to_string(),
            created_at: item.created_at.to_rfc3339(),
        }
    }
}

impl From<dto::OrderTaxLineResponse> for GqlOrderTaxLine {
    fn from(item: dto::OrderTaxLineResponse) -> Self {
        Self {
            id: item.id,
            order_id: item.order_id,
            line_item_id: item.line_item_id,
            shipping_option_id: item.shipping_option_id,
            description: item.description,
            provider_id: item.provider_id,
            rate: item.rate.to_string(),
            amount: item.amount.to_string(),
            currency_code: item.currency_code,
            metadata: item.metadata.to_string(),
            created_at: item.created_at.to_rfc3339(),
            updated_at: item.updated_at.to_rfc3339(),
        }
    }
}

impl From<dto::OrderChangeResponse> for GqlOrderChange {
    fn from(value: dto::OrderChangeResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            order_id: value.order_id,
            created_by: value.created_by,
            change_type: value.change_type,
            status: value.status,
            description: value.description,
            preview: value.preview.to_string(),
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
            applied_at: value.applied_at.map(|value| value.to_rfc3339()),
            cancelled_at: value.cancelled_at.map(|value| value.to_rfc3339()),
        }
    }
}

impl From<dto::OrderReturnResponse> for GqlOrderReturn {
    fn from(value: dto::OrderReturnResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            order_id: value.order_id,
            reason: value.reason,
            note: value.note,
            status: value.status,
            resolution_type: value.resolution_type,
            refund_id: value.refund_id,
            order_change_id: value.order_change_id,
            metadata: value.metadata.to_string(),
            items: value.items.into_iter().map(Into::into).collect(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
            completed_at: value.completed_at.map(|value| value.to_rfc3339()),
            cancelled_at: value.cancelled_at.map(|value| value.to_rfc3339()),
        }
    }
}

impl From<crate::ReturnDecisionResponse> for GqlReturnDecision {
    fn from(value: crate::ReturnDecisionResponse) -> Self {
        Self {
            action: value.action,
            order_return: value.order_return.into(),
            refund: value.refund.map(Into::into),
            order_change: value.order_change.map(Into::into),
            metadata: value.metadata.to_string(),
        }
    }
}

impl From<dto::OrderReturnItemResponse> for GqlOrderReturnItem {
    fn from(value: dto::OrderReturnItemResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            return_id: value.return_id,
            order_id: value.order_id,
            line_item_id: value.line_item_id,
            quantity: value.quantity,
            reason: value.reason,
            note: value.note,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
        }
    }
}

impl From<dto::PaymentCollectionResponse> for GqlPaymentCollection {
    fn from(value: dto::PaymentCollectionResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            cart_id: value.cart_id,
            order_id: value.order_id,
            customer_id: value.customer_id,
            status: value.status,
            currency_code: value.currency_code,
            amount: value.amount.to_string(),
            authorized_amount: value.authorized_amount.to_string(),
            captured_amount: value.captured_amount.to_string(),
            refunded_amount: value.refunded_amount.to_string(),
            provider_id: value.provider_id,
            cancellation_reason: value.cancellation_reason,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
            authorized_at: value.authorized_at.map(|value| value.to_rfc3339()),
            captured_at: value.captured_at.map(|value| value.to_rfc3339()),
            cancelled_at: value.cancelled_at.map(|value| value.to_rfc3339()),
            payments: value.payments.into_iter().map(Into::into).collect(),
            refunds: value.refunds.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<dto::PaymentResponse> for GqlPayment {
    fn from(value: dto::PaymentResponse) -> Self {
        Self {
            id: value.id,
            payment_collection_id: value.payment_collection_id,
            provider_id: value.provider_id,
            provider_payment_id: value.provider_payment_id,
            status: value.status,
            currency_code: value.currency_code,
            amount: value.amount.to_string(),
            captured_amount: value.captured_amount.to_string(),
            error_message: value.error_message,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
            authorized_at: value.authorized_at.map(|value| value.to_rfc3339()),
            captured_at: value.captured_at.map(|value| value.to_rfc3339()),
            cancelled_at: value.cancelled_at.map(|value| value.to_rfc3339()),
        }
    }
}

impl From<dto::RefundResponse> for GqlRefund {
    fn from(value: dto::RefundResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            payment_collection_id: value.payment_collection_id,
            status: value.status,
            currency_code: value.currency_code,
            amount: value.amount.to_string(),
            reason: value.reason,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
            refunded_at: value.refunded_at.map(|value| value.to_rfc3339()),
            cancelled_at: value.cancelled_at.map(|value| value.to_rfc3339()),
        }
    }
}

impl From<dto::FulfillmentResponse> for GqlFulfillment {
    fn from(value: dto::FulfillmentResponse) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id,
            order_id: value.order_id,
            shipping_option_id: value.shipping_option_id,
            customer_id: value.customer_id,
            status: value.status,
            carrier: value.carrier,
            tracking_number: value.tracking_number,
            delivered_note: value.delivered_note,
            cancellation_reason: value.cancellation_reason,
            items: value.items.into_iter().map(Into::into).collect(),
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
            shipped_at: value.shipped_at.map(|value| value.to_rfc3339()),
            delivered_at: value.delivered_at.map(|value| value.to_rfc3339()),
            cancelled_at: value.cancelled_at.map(|value| value.to_rfc3339()),
        }
    }
}

impl From<dto::FulfillmentItemResponse> for GqlFulfillmentItem {
    fn from(value: dto::FulfillmentItemResponse) -> Self {
        Self {
            id: value.id,
            fulfillment_id: value.fulfillment_id,
            order_line_item_id: value.order_line_item_id,
            quantity: value.quantity,
            shipped_quantity: value.shipped_quantity,
            delivered_quantity: value.delivered_quantity,
            metadata: value.metadata.to_string(),
            created_at: value.created_at.to_rfc3339(),
            updated_at: value.updated_at.to_rfc3339(),
        }
    }
}

#[derive(Enum, Copy, Clone, Eq, PartialEq, Debug)]
pub enum GqlRelationType {
    CrossSell,
    UpSell,
    Related,
    Accessory,
    Alternative,
}

impl From<GqlRelationType> for rustok_product_relations_ports::dto::RelationType {
    fn from(t: GqlRelationType) -> Self {
        match t {
            GqlRelationType::CrossSell => {
                rustok_product_relations_ports::dto::RelationType::CrossSell
            }
            GqlRelationType::UpSell => rustok_product_relations_ports::dto::RelationType::UpSell,
            GqlRelationType::Related => rustok_product_relations_ports::dto::RelationType::Related,
            GqlRelationType::Accessory => {
                rustok_product_relations_ports::dto::RelationType::Accessory
            }
            GqlRelationType::Alternative => {
                rustok_product_relations_ports::dto::RelationType::Alternative
            }
        }
    }
}

impl TryFrom<rustok_product_relations_ports::dto::RelationType> for GqlRelationType {
    type Error = rustok_api::PortError;

    fn try_from(
        relation_type: rustok_product_relations_ports::dto::RelationType,
    ) -> Result<Self, Self::Error> {
        match relation_type {
            rustok_product_relations_ports::dto::RelationType::CrossSell => {
                Ok(GqlRelationType::CrossSell)
            }
            rustok_product_relations_ports::dto::RelationType::UpSell => {
                Ok(GqlRelationType::UpSell)
            }
            rustok_product_relations_ports::dto::RelationType::Related => {
                Ok(GqlRelationType::Related)
            }
            rustok_product_relations_ports::dto::RelationType::Accessory => {
                Ok(GqlRelationType::Accessory)
            }
            rustok_product_relations_ports::dto::RelationType::Alternative => {
                Ok(GqlRelationType::Alternative)
            }
            rustok_product_relations_ports::dto::RelationType::Custom(_) => {
                Err(rustok_api::PortError::validation(
                    "product_relation.invalid_input",
                    "custom relation types are unavailable through the GraphQL enum contract",
                ))
            }
        }
    }
}

#[derive(SimpleObject, Clone)]
pub struct GqlProductRelation {
    pub id: Uuid,
    pub product_id: Uuid,
    pub related_product_id: Uuid,
    pub relation_type: GqlRelationType,
    pub position: i32,
    pub metadata: Json<serde_json::Value>,
    pub created_at: String,
    pub updated_at: String,
}

impl TryFrom<rustok_product_relations_ports::dto::ProductRelationDto> for GqlProductRelation {
    type Error = rustok_api::PortError;

    fn try_from(
        r: rustok_product_relations_ports::dto::ProductRelationDto,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            id: r.id,
            product_id: r.product_id,
            related_product_id: r.related_product_id,
            relation_type: r.relation_type.try_into()?,
            position: r.position,
            metadata: Json(r.metadata),
            created_at: r.created_at.to_rfc3339(),
            updated_at: r.updated_at.to_rfc3339(),
        })
    }
}

#[derive(InputObject)]
pub struct AddProductRelationInput {
    pub product_id: Uuid,
    pub related_product_id: Uuid,
    pub relation_type: GqlRelationType,
    pub position: Option<i32>,
    pub metadata: Option<Json<serde_json::Value>>,
}

#[derive(InputObject)]
pub struct UpdateProductRelationInput {
    pub position: Option<i32>,
    pub metadata: Option<Json<serde_json::Value>>,
}

#[derive(SimpleObject, Clone)]
pub struct GqlBrandTranslation {
    pub locale: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(SimpleObject, Clone)]
#[graphql(complex)]
pub struct GqlBrand {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub logo_media_id: Option<Uuid>,
    pub banner_media_id: Option<Uuid>,
    pub website_url: Option<String>,
    pub is_active: bool,
    pub metadata: Json<serde_json::Value>,
    pub translations: Vec<GqlBrandTranslation>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<rustok_brand_ports::dto::BrandDto> for GqlBrand {
    fn from(b: rustok_brand_ports::dto::BrandDto) -> Self {
        Self {
            id: b.id,
            tenant_id: b.tenant_id,
            slug: b.slug,
            name: b.name,
            description: b.description,
            logo_media_id: b.logo_media_id,
            banner_media_id: b.banner_media_id,
            website_url: b.website_url,
            is_active: b.is_active,
            metadata: Json(b.metadata),
            translations: b
                .translations
                .into_iter()
                .map(|t| GqlBrandTranslation {
                    locale: t.locale,
                    name: t.name,
                    description: t.description,
                })
                .collect(),
            created_at: b.created_at.to_rfc3339(),
            updated_at: b.updated_at.to_rfc3339(),
        }
    }
}

#[derive(SimpleObject, Clone)]
pub struct GqlBrandListResponse {
    pub items: Vec<GqlBrand>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
}

#[derive(InputObject, Clone, Default)]
pub struct GqlBrandFilter {
    pub search: Option<String>,
    pub is_active: Option<bool>,
    pub category_id: Option<Uuid>,
}

#[derive(InputObject, Clone)]
pub struct CreateBrandInputGql {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub logo_media_id: Option<Uuid>,
    pub banner_media_id: Option<Uuid>,
    pub website_url: Option<String>,
    pub is_active: Option<bool>,
    pub metadata: Option<Json<serde_json::Value>>,
}

#[derive(InputObject, Clone, Default)]
pub struct UpdateBrandInputGql {
    pub slug: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub logo_media_id: MaybeUndefined<Uuid>,
    pub banner_media_id: Option<Uuid>,
    pub website_url: Option<String>,
    pub is_active: Option<bool>,
    pub metadata: Option<Json<serde_json::Value>>,
}

#[derive(SimpleObject, Clone)]
pub struct GqlBundleTranslation {
    pub locale: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(SimpleObject, Clone)]
pub struct GqlBundleItem {
    pub id: Uuid,
    pub bundle_id: Uuid,
    pub product_id: Uuid,
    pub variant_id: Option<Uuid>,
    pub quantity: i32,
    pub is_optional: bool,
    pub discount_rate: Option<Decimal>,
    pub position: i32,
}

impl From<rustok_product_bundles_ports::dto::BundleItemDto> for GqlBundleItem {
    fn from(item: rustok_product_bundles_ports::dto::BundleItemDto) -> Self {
        Self {
            id: item.id,
            bundle_id: item.bundle_id,
            product_id: item.product_id,
            variant_id: item.variant_id,
            quantity: item.quantity,
            is_optional: item.is_optional,
            discount_rate: item.discount_rate,
            position: item.position,
        }
    }
}

#[derive(SimpleObject, Clone)]
pub struct GqlBundle {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub bundle_product_id: Option<Uuid>,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub bundle_type: String,
    pub status: String,
    pub discount_type: String,
    pub discount_value: Decimal,
    pub metadata: Json<serde_json::Value>,
    pub items: Vec<GqlBundleItem>,
    pub translations: Vec<GqlBundleTranslation>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<rustok_product_bundles_ports::dto::BundleDto> for GqlBundle {
    fn from(b: rustok_product_bundles_ports::dto::BundleDto) -> Self {
        Self {
            id: b.id,
            tenant_id: b.tenant_id,
            bundle_product_id: b.bundle_product_id,
            slug: b.slug,
            name: b.name,
            description: b.description,
            bundle_type: b.bundle_type,
            status: b.status,
            discount_type: b.discount_type,
            discount_value: b.discount_value,
            metadata: Json(b.metadata),
            items: b.items.into_iter().map(Into::into).collect(),
            translations: b
                .translations
                .into_iter()
                .map(|t| GqlBundleTranslation {
                    locale: t.locale,
                    name: t.name,
                    description: t.description,
                })
                .collect(),
            created_at: b.created_at.to_rfc3339(),
            updated_at: b.updated_at.to_rfc3339(),
        }
    }
}

#[derive(SimpleObject, Clone)]
pub struct GqlBundleListResponse {
    pub items: Vec<GqlBundle>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
}

#[derive(InputObject, Clone, Default)]
pub struct GqlBundleFilter {
    pub search: Option<String>,
    pub status: Option<String>,
    pub bundle_type: Option<String>,
    /// Restricts to the Bundle owned by this root Product; it does not search component items.
    pub product_id: Option<Uuid>,
}

#[derive(InputObject, Clone)]
pub struct CreateBundleInputGql {
    pub bundle_product_id: Option<Uuid>,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub bundle_type: Option<String>,
    pub status: Option<String>,
    pub discount_type: Option<String>,
    pub discount_value: Option<Decimal>,
    pub metadata: Option<Json<serde_json::Value>>,
}

#[derive(InputObject, Clone, Default)]
pub struct UpdateBundleInputGql {
    /// Omitted keeps the current owner Product; explicit `null` clears it.
    pub bundle_product_id: MaybeUndefined<Uuid>,
    pub slug: Option<String>,
    /// Omitted keeps the localized name; explicit `null` is rejected because a translation name
    /// is required.
    pub name: MaybeUndefined<String>,
    /// Omitted keeps the localized description; explicit `null` clears it.
    pub description: MaybeUndefined<String>,
    pub bundle_type: Option<String>,
    pub status: Option<String>,
    pub discount_type: Option<String>,
    pub discount_value: Option<Decimal>,
    /// Omitted keeps metadata; explicit `null` resets it to the empty object.
    pub metadata: MaybeUndefined<Json<serde_json::Value>>,
}

#[derive(InputObject, Clone)]
pub struct BundleItemInputGql {
    pub product_id: Uuid,
    pub variant_id: Option<Uuid>,
    pub quantity: Option<i32>,
    pub is_optional: Option<bool>,
    pub discount_rate: Option<Decimal>,
    pub position: Option<i32>,
}

#[cfg(test)]
mod revision_tests {
    use super::{GqlRelationType, UpdateProductInput, graphql_patch};
    use async_graphql::MaybeUndefined;
    use rustok_api::Patch;
    use rustok_product_relations_ports::dto::RelationType;
    use uuid::Uuid;

    #[test]
    fn price_input_requires_major_unit_decimal_strings_at_graphql_admission() {
        use super::PriceInput;
        use async_graphql::{InputType, Value};

        let parse = |amount: Value, compare_at_amount: Value| {
            PriceInput::parse(Some(Value::Object(
                [
                    (
                        async_graphql::Name::new("currencyCode"),
                        Value::String("KWD".into()),
                    ),
                    (async_graphql::Name::new("amount"), amount),
                    (
                        async_graphql::Name::new("compareAtAmount"),
                        compare_at_amount,
                    ),
                ]
                .into_iter()
                .collect(),
            )))
        };
        assert!(parse(Value::Number(1250.into()), Value::Null).is_err());
        assert!(parse(Value::String("12.500".into()), Value::Number(1500.into())).is_err());
        let price = parse(
            Value::String("9007199254740993.001".into()),
            Value::String("0".into()),
        )
        .unwrap_or_else(|_| panic!("decimal strings must be admitted"));
        assert_eq!(price.amount, "9007199254740993.001");
        assert_eq!(price.compare_at_amount.as_deref(), Some("0"));
        let zero = parse(Value::String("0".into()), Value::Null)
            .unwrap_or_else(|_| panic!("zero must be admitted"));
        assert_eq!(zero.amount, "0");
        assert_eq!(zero.compare_at_amount, None);
    }

    #[test]
    fn graphql_patch_keeps_clears_and_sets() {
        assert_eq!(
            graphql_patch(MaybeUndefined::<String>::Undefined),
            Patch::Keep
        );
        assert_eq!(graphql_patch(MaybeUndefined::<String>::Null), Patch::Clear);
        assert_eq!(
            graphql_patch(MaybeUndefined::Value("acme".to_string())),
            Patch::Set("acme".to_string())
        );
    }

    #[test]
    fn category_patch_preserves_the_uuid_scope() {
        let category_id = Uuid::from_u128(7);
        assert_eq!(
            graphql_patch(MaybeUndefined::Value(category_id)),
            Patch::Set(category_id)
        );
    }

    #[test]
    fn graphql_relation_type_maps_to_the_canonical_domain_type() {
        assert_eq!(
            RelationType::from(GqlRelationType::CrossSell),
            RelationType::CrossSell
        );
        assert_eq!(
            RelationType::from(GqlRelationType::Alternative),
            RelationType::Alternative
        );
    }

    #[test]
    fn update_input_carries_the_predecessor_revision() {
        let input = UpdateProductInput {
            attribute_values: Default::default(),
            translations: None,
            seller_id: MaybeUndefined::Undefined,
            vendor: MaybeUndefined::Null,
            product_type: MaybeUndefined::Undefined,
            shipping_profile_slug: MaybeUndefined::Undefined,
            primary_category_id: MaybeUndefined::Undefined,
            tags: None,
            custom_fields: None,
            status: None,
            brands: None,
            revision: Some(4),
        };

        assert_eq!(input.revision, Some(4));
        assert_eq!(graphql_patch(input.vendor), Patch::Clear);
        assert_eq!(graphql_patch(input.seller_id), Patch::Keep);
    }
}

/// Definition lifecycle inputs map once to the Product owner command. Responses use the
/// owner-owned, bounded JSON projection identically in GraphQL and native server functions.
#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum AttributeDefinitionActionInput {
    Update,
    Archive,
    Restore,
}

#[derive(InputObject)]
pub struct AttributeDefinitionCopyInput {
    pub label: String,
    pub help_text: Option<String>,
    pub facet_label: Option<String>,
    pub seo_label: Option<String>,
}

#[derive(InputObject)]
pub struct AttributeDefinitionPatchInput {
    pub translation: Option<AttributeDefinitionCopyInput>,
    pub is_filterable: Option<bool>,
    pub is_searchable: Option<bool>,
    pub is_sortable: Option<bool>,
    pub is_comparable: Option<bool>,
    pub show_on_storefront: Option<bool>,
    pub show_in_admin_grid: Option<bool>,
    pub search_weight: Option<i32>,
    pub position: Option<i32>,
}

#[derive(InputObject)]
pub struct AttributeOptionDefinitionPatchInput {
    pub label: Option<String>,
    pub position: Option<i32>,
}

#[derive(InputObject)]
#[graphql(name = "UpdateProductAttributeDefinitionInput")]
pub struct UpdateAttributeDefinitionInputObject {
    pub attribute_id: Uuid,
    pub option_id: Option<Uuid>,
    pub locale: String,
    pub expected_state: String,
    pub action: AttributeDefinitionActionInput,
    pub attribute_patch: Option<AttributeDefinitionPatchInput>,
    pub option_patch: Option<AttributeOptionDefinitionPatchInput>,
}

impl From<UpdateAttributeDefinitionInputObject>
    for rustok_product_ports::UpdateAttributeDefinitionInput
{
    fn from(value: UpdateAttributeDefinitionInputObject) -> Self {
        use rustok_product_ports::*;
        Self {
            attribute_id: value.attribute_id,
            option_id: value.option_id,
            locale: value.locale,
            expected_state: value.expected_state,
            action: match value.action {
                AttributeDefinitionActionInput::Update => AttributeDefinitionAction::Update,
                AttributeDefinitionActionInput::Archive => AttributeDefinitionAction::Archive,
                AttributeDefinitionActionInput::Restore => AttributeDefinitionAction::Restore,
            },
            attribute_patch: value.attribute_patch.map(|patch| AttributeDefinitionPatch {
                translation: patch.translation.map(|copy| AttributeDefinitionCopy {
                    label: copy.label,
                    help_text: copy.help_text,
                    facet_label: copy.facet_label,
                    seo_label: copy.seo_label,
                }),
                is_filterable: patch.is_filterable,
                is_searchable: patch.is_searchable,
                is_sortable: patch.is_sortable,
                is_comparable: patch.is_comparable,
                show_on_storefront: patch.show_on_storefront,
                show_in_admin_grid: patch.show_in_admin_grid,
                search_weight: patch.search_weight,
                position: patch.position,
            }),
            option_patch: value
                .option_patch
                .map(|patch| AttributeOptionDefinitionPatch {
                    label: patch.label,
                    position: patch.position,
                }),
        }
    }
}
