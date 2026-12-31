use crate::CartResponse;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeliveryGroupKey {
    pub shipping_profile_slug: String,
    pub seller_id: Option<String>,
    pub seller_scope: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeliveryGroupSnapshot {
    pub key: DeliveryGroupKey,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CartLineItemPricingUpdate {
    pub line_item_id: Uuid,
    /// Quantity for which Pricing supplied this unit-price/adjustment observation.
    pub quantity: i32,
    pub unit_price: Decimal,
    pub pricing_adjustment: Option<CartPricingAdjustmentUpdate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CartPricingAdjustmentUpdate {
    pub source_id: Option<String>,
    pub amount: Decimal,
    pub metadata: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CartPromotionKind {
    PercentageDiscount,
    FixedDiscount,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CartPromotionPreview {
    pub tenant_id: Uuid,
    pub cart_id: Uuid,
    pub scope: crate::CartPromotionScopeRequest,
    pub source_id: String,
    pub requested_amount: Decimal,
    pub kind: CartPromotionKind,
    pub line_item_id: Option<Uuid>,
    pub currency_code: String,
    pub base_amount: Decimal,
    pub adjustment_amount: Decimal,
    pub adjusted_amount: Decimal,
}

/// Complete target-context price observation. It never authorizes a Cart mutation by itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CartContextPricingPlan {
    pub scope: CartPricingScope,
    pub updates: Vec<CartLineItemPricingUpdate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CartContextPricing {
    /// Owner checkout/materialization only; a nonempty Cart's unit-price basis must not change.
    Preserve,
    /// Buyer context changes require exact target scope and complete current-line coverage.
    Reprice(CartContextPricingPlan),
}

/// Bound for one optimistic priced operation, not a historical Cart storage/retention limit.
pub const MAX_PRICED_CART_LINES: usize = 1024;

/// Stored Cart scope. Country participates in context correlation and tax, not current unit-price selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CartPricingScope {
    pub currency_code: String,
    pub region_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub locale_code: Option<String>,
    pub country_code: Option<String>,
}

impl CartPricingScope {
    pub fn capture(cart: &CartResponse) -> Self {
        Self {
            currency_code: cart.currency_code.clone(),
            region_id: cart.region_id,
            channel_id: cart.channel_id,
            channel_slug: cart.channel_slug.clone(),
            locale_code: cart.locale_code.clone(),
            country_code: cart.country_code.clone(),
        }
    }

    pub fn with_input(mut self, input: &crate::UpdateCartContextInput) -> Self {
        self.region_id = input.region_id;
        self.locale_code = input.locale_code.clone();
        self.country_code = input.country_code.clone();
        self
    }

    pub fn same_price_basis(&self, other: &Self) -> bool {
        self.currency_code == other.currency_code
            && self.region_id == other.region_id
            && self.channel_id == other.channel_id
            && self.channel_slug == other.channel_slug
            && self.locale_code == other.locale_code
        // Country/shipping feed the existing transactional tax/shipping calculation. Pricing's
        // unit-price request currently has no country selector; do not invent another price model.
    }
}
