use sea_orm::DatabaseConnection;
use std::sync::Arc;

pub use rustok_cart_ports::{
    CartCheckoutLifecycleRequest, CartCheckoutPort, CartCheckoutSnapshotRequest,
    CartContextUpdateRequest, CartPromotionKindRequest, CartPromotionPort, CartPromotionRequest,
    CartPromotionScopeRequest, CartStorefrontAddLineItemRequest, CartStorefrontCreateRequest,
    CartStorefrontLineItemPricingRequest, CartStorefrontPort, CartStorefrontReadRequest,
    CartStorefrontRemoveLineItemRequest, CartStorefrontRepriceRequest,
};

/// Builds the owner-managed guarded storefront provider.
pub fn in_process_cart_storefront_port(
    db: DatabaseConnection,
    locales: Option<crate::CartLocalePolicy>,
) -> Arc<dyn CartStorefrontPort> {
    crate::guarded_ports::guarded_cart_storefront_port(db, locales)
}
