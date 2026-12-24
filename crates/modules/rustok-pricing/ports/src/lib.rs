//! Portable Pricing owner contracts.
mod contracts;
pub mod dto;
pub mod error;
mod price_list_owner;
mod types;
pub use contracts::*;
pub use dto::*;
pub use error::{PricingPublicError, map_pricing_port_error};
pub use price_list_owner::*;
pub use types::*;

use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

/// Maximum Products in one storefront card-price request.
pub const MAX_STOREFRONT_CARD_PRICE_PRODUCTS: usize = 48;

/// Grant only to the authenticated storefront Product caller.
pub const STOREFRONT_CARD_PRICE_READ_CLAIM: &str = "pricing.storefront_cards.read";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontCardPriceRequest {
    pub product_ids: Vec<Uuid>,
    pub currency_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontCardPrice {
    pub currency_code: String,
    pub amount: Decimal,
    pub compare_at_amount: Option<Decimal>,
    pub on_sale: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontCardPriceItem {
    pub product_id: Uuid,
    /// No eligible price for this Product and currency, not an unavailable owner.
    pub price: Option<StorefrontCardPrice>,
}

/// Read-only Pricing capability called by the Product owner for a selected storefront page.
#[async_trait]
pub trait StorefrontCardPriceReadPort: Send + Sync {
    /// The caller must be trusted to select Product visibility for the current channel.
    /// The Pricing owner verifies Channel and SKU scope independently before reading prices.
    /// A successful response has exactly one item per requested Product, in request order.
    async fn read_storefront_card_prices(
        &self,
        context: PortContext,
        request: StorefrontCardPriceRequest,
    ) -> Result<Vec<StorefrontCardPriceItem>, PortError>;
}

#[cfg(any(feature = "grpc-client", feature = "grpc-server"))]
pub mod grpc;

mod key;
pub use key::scoped_caller_idempotency_key;
