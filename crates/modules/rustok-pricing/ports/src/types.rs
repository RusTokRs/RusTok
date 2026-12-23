use rust_decimal::Decimal;
use rustok_product_ports::ProductStatus;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceResolutionContext {
    pub currency_code: String,
    pub region_id: Option<Uuid>,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub quantity: Option<i32>,
}

/// Provenance is an observation, not a price reservation or an optimistic write token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PriceResolutionSource {
    Base {
        price_id: Uuid,
    },
    PriceListOverride {
        price_id: Uuid,
        price_list_id: Uuid,
    },
    PriceListRule {
        price_id: Uuid,
        price_list_id: Uuid,
        rule: PriceListRule,
    },
}

impl PriceResolutionSource {
    pub fn price_id(&self) -> Uuid {
        match self {
            Self::Base { price_id }
            | Self::PriceListOverride { price_id, .. }
            | Self::PriceListRule { price_id, .. } => *price_id,
        }
    }

    pub fn rule(&self) -> Option<&PriceListRule> {
        match self {
            Self::PriceListRule { rule, .. } => Some(rule),
            Self::Base { .. } | Self::PriceListOverride { .. } => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Base { .. } => "base",
            Self::PriceListOverride { .. } => "price_list_override",
            Self::PriceListRule { .. } => "price_list_rule",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedPrice {
    pub source: PriceResolutionSource,
    pub currency_code: String,
    pub amount: Decimal,
    pub compare_at_amount: Option<Decimal>,
    pub discount_percent: Option<Decimal>,
    pub on_sale: bool,
    pub region_id: Option<Uuid>,
    pub min_quantity: Option<i32>,
    pub max_quantity: Option<i32>,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivePriceListOption {
    pub id: Uuid,
    pub name: String,
    pub list_type: String,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub rule_kind: Option<String>,
    pub adjustment_percent: Option<Decimal>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PriceAdjustmentKind {
    PercentageDiscount,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PriceAdjustmentPreview {
    pub kind: PriceAdjustmentKind,
    pub currency_code: String,
    pub current_amount: Decimal,
    pub base_amount: Decimal,
    pub adjustment_percent: Decimal,
    pub adjusted_amount: Decimal,
    pub compare_at_amount: Option<Decimal>,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PriceListRuleKind {
    PercentageDiscount,
}

impl PriceListRuleKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PercentageDiscount => "percentage_discount",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceListRule {
    pub kind: PriceListRuleKind,
    pub adjustment_percent: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminPricingProductList {
    pub items: Vec<AdminPricingProductListItem>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminPricingProductListItem {
    pub id: Uuid,
    pub status: ProductStatus,
    pub seller_id: Option<String>,
    pub title: String,
    pub handle: String,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub tags: Vec<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub published_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminPricingProductDetail {
    pub id: Uuid,
    pub status: ProductStatus,
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub published_at: Option<chrono::DateTime<chrono::Utc>>,
    pub translations: Vec<AdminPricingProductTranslation>,
    pub variants: Vec<AdminPricingVariant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminPricingProductTranslation {
    pub locale: String,
    pub title: String,
    pub handle: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminPricingVariant {
    pub id: Uuid,
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub title: String,
    pub combination_identity: Option<String>,
    pub prices: Vec<AdminPricingPrice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminPricingPrice {
    pub currency_code: String,
    pub amount: Decimal,
    pub compare_at_amount: Option<Decimal>,
    pub discount_percent: Option<Decimal>,
    pub on_sale: bool,
    pub price_list_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub min_quantity: Option<i32>,
    pub max_quantity: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorefrontPricingProductList {
    pub items: Vec<StorefrontPricingProductListItem>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorefrontPricingProductListItem {
    pub id: Uuid,
    pub title: String,
    pub handle: String,
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub published_at: Option<chrono::DateTime<chrono::Utc>>,
    pub variant_count: u64,
    pub sale_variant_count: u64,
    pub currencies: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorefrontPricingProductDetail {
    pub id: Uuid,
    pub status: ProductStatus,
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub published_at: Option<chrono::DateTime<chrono::Utc>>,
    pub translations: Vec<StorefrontPricingProductTranslation>,
    pub variants: Vec<StorefrontPricingVariant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorefrontPricingProductTranslation {
    pub locale: String,
    pub title: String,
    pub handle: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorefrontPricingVariant {
    pub id: Uuid,
    pub title: String,
    pub sku: Option<String>,
    pub prices: Vec<StorefrontPricingPrice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorefrontPricingPrice {
    pub currency_code: String,
    pub amount: Decimal,
    pub compare_at_amount: Option<Decimal>,
    pub discount_percent: Option<Decimal>,
    pub on_sale: bool,
}
