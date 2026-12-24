use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_PRICE_RESOLUTION_VARIANTS: usize = rustok_product_ports::MAX_VARIANT_IDENTITY_BATCH;

/// Optional compare-and-set precondition for the exact canonical price tier.
/// Absent is distinct from an unconditional command. Match checks take place
/// under the same SKU/price-list locks as the write, not at a preflight read.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ExpectedPriceState {
    Absent,
    Present {
        amount: Decimal,
        compare_at_amount: Option<Decimal>,
    },
}

/// The observed operational list policy, excluding localized copy. This is
/// a state comparison, not a monotonic revision/ABA token.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExpectedPriceListState {
    pub list_type: String,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub rule_kind: Option<String>,
    pub adjustment_percent: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UpsertVariantPriceRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_price: Option<ExpectedPriceState>,
    pub variant_id: Uuid,
    pub price_list_id: Option<Uuid>,
    pub currency_code: String,
    pub amount: Decimal,
    pub compare_at_amount: Option<Decimal>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub min_quantity: Option<i32>,
    pub max_quantity: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetPriceListScopeRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_list: Option<ExpectedPriceListState>,
    pub price_list_id: Uuid,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApplyVariantDiscountRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_price: Option<ExpectedPriceState>,
    pub variant_id: Uuid,
    pub price_list_id: Option<Uuid>,
    pub currency_code: String,
    pub discount_percent: Decimal,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SetPriceListPercentageRuleRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_list: Option<ExpectedPriceListState>,
    pub price_list_id: Uuid,
    pub adjustment_percent: Option<Decimal>,
    pub fallback_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolveProductPriceRequest {
    pub product_id: Option<Uuid>,
    pub variant_id: Uuid,
    pub region_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub price_list_id: Option<Uuid>,
    pub quantity: Option<i32>,
    pub currency_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolveProductPricesRequest {
    pub product_id: Option<Uuid>,
    pub variant_ids: Vec<Uuid>,
    pub pricing: crate::PriceResolutionContext,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProductPriceResolutionSnapshot {
    pub product_id: Uuid,
    pub variant_id: Uuid,
    /// None is an authoritative absent price, not a transport/identity/context failure.
    pub price: Option<crate::ResolvedPrice>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedProductPricesSnapshot {
    pub context: crate::PriceResolutionContext,
    pub resolved_at: chrono::DateTime<chrono::Utc>,
    pub items: Vec<ProductPriceResolutionSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorefrontProductPricingListRequest {
    pub fallback_locale: Option<String>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub page: u64,
    pub per_page: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PriceListProjectionRequest {
    pub price_list_id: Uuid,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActivePriceListProjectionRequest {
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub fallback_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdminProductPricingListRequest {
    pub fallback_locale: Option<String>,
    pub search: Option<String>,
    pub status: Option<rustok_product_ports::ProductStatus>,
    pub page: u64,
    pub per_page: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdminProductPricingProjectionRequest {
    pub product_id: Uuid,
    pub fallback_locale: Option<String>,
    pub selected_price_list_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorefrontProductPricingProjectionRequest {
    pub public_channel_id: Option<Uuid>,
    pub subject: rustok_product_ports::StorefrontProductProjectionSubject,
    pub fallback_locale: Option<String>,
    pub public_channel_slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PreviewVariantDiscountRequest {
    pub variant_id: Uuid,
    pub price_list_id: Option<Uuid>,
    pub currency_code: String,
    pub discount_percent: Decimal,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedProductPriceSnapshot {
    pub source: crate::PriceResolutionSource,
    pub context: crate::PriceResolutionContext,
    pub resolved_at: chrono::DateTime<chrono::Utc>,
    pub product_id: Uuid,
    pub variant_id: Uuid,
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

impl From<ResolvedProductPriceSnapshot> for crate::ResolvedPrice {
    fn from(snapshot: ResolvedProductPriceSnapshot) -> Self {
        Self {
            source: snapshot.source,
            currency_code: snapshot.currency_code,
            amount: snapshot.amount,
            compare_at_amount: snapshot.compare_at_amount,
            discount_percent: snapshot.discount_percent,
            on_sale: snapshot.on_sale,
            region_id: snapshot.region_id,
            min_quantity: snapshot.min_quantity,
            max_quantity: snapshot.max_quantity,
            price_list_id: snapshot.price_list_id,
            channel_id: snapshot.channel_id,
            channel_slug: snapshot.channel_slug,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PriceListProjectionSnapshot {
    pub price_list_id: Uuid,
    pub title: String,
    pub currency_code: Option<String>,
    pub starts_at: Option<String>,
    pub ends_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActivePriceListProjectionSnapshot {
    pub price_list_id: Uuid,
    pub title: String,
    pub list_type: String,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub rule_kind: Option<String>,
    pub adjustment_percent: Option<Decimal>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PriceResolutionContext, PriceResolutionSource, ResolvedPrice};

    #[test]
    fn portable_snapshot_conversion_preserves_economic_and_scope_fields() {
        let list = Uuid::new_v4();
        let channel = Uuid::new_v4();
        let region = Uuid::new_v4();
        let source = PriceResolutionSource::PriceListOverride {
            price_id: Uuid::new_v4(),
            price_list_id: list,
        };
        let price = ResolvedPrice::from(ResolvedProductPriceSnapshot {
            source: source.clone(),
            context: PriceResolutionContext {
                currency_code: "USD".into(),
                region_id: Some(region),
                price_list_id: Some(list),
                channel_id: Some(channel),
                channel_slug: Some("shop".into()),
                quantity: Some(2),
            },
            resolved_at: Default::default(),
            product_id: Uuid::new_v4(),
            variant_id: Uuid::new_v4(),
            currency_code: "USD".into(),
            amount: Decimal::new(800, 2),
            compare_at_amount: Some(Decimal::new(1000, 2)),
            discount_percent: Some(Decimal::new(20, 0)),
            on_sale: true,
            region_id: Some(region),
            min_quantity: Some(2),
            max_quantity: Some(5),
            price_list_id: Some(list),
            channel_id: Some(channel),
            channel_slug: Some("shop".into()),
        });
        assert_eq!(price.source, source);
        assert_eq!(price.amount, Decimal::new(800, 2));
        assert_eq!(price.compare_at_amount, Some(Decimal::new(1000, 2)));
        assert_eq!(price.discount_percent, Some(Decimal::new(20, 0)));
        assert!(price.on_sale);
        assert_eq!(
            (price.region_id, price.price_list_id, price.channel_id),
            (Some(region), Some(list), Some(channel))
        );
        assert_eq!(price.channel_slug.as_deref(), Some("shop"));
        assert_eq!((price.min_quantity, price.max_quantity), (Some(2), Some(5)));
    }
}
