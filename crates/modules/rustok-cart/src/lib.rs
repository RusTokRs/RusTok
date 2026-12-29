//! # RusToK Cart
//!
//! Cart domain module for the RusToK commerce platform.
//!
//! Owns shopping carts, line items, cart promotions, guest cart capabilities,
//! checkout snapshots, and atomic checkout transitions.

#![deny(clippy::float_arithmetic)]

#[cfg(feature = "server")]
mod atomic_checkout_guard;
#[cfg(feature = "server")]
mod atomic_checkout_port;
#[cfg(feature = "server")]
mod checkout_snapshot;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
mod guarded_ports;
#[cfg(feature = "server")]
pub mod guest_access;
#[cfg(feature = "server")]
pub mod guest_access_http;
#[cfg(feature = "server")]
pub mod marketplace_snapshot;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
mod owner_ports;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
mod pricing_context_guard;
#[cfg(feature = "server")]
mod promotion_guard;

#[cfg(feature = "server")]
pub use pricing_context_guard::{CartPricingContextGuard, CartPricingScope, MAX_PRICED_CART_LINES};
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
mod shipping_runtime;
#[cfg(feature = "server")]
pub use shipping_runtime::CartShippingRuntime;
#[cfg(feature = "server")]
mod region_runtime;
#[cfg(feature = "server")]
pub use region_runtime::{CartRegionPolicyFuture, CartRegionTaxPolicyRuntime};

#[cfg(feature = "server")]
pub use atomic_checkout_guard::{
    AdmittedStorefrontCheckoutCart, AtomicCartCheckoutBinding, AtomicCartCheckoutHandle,
    StorefrontCheckoutCartBinding, admit_in_process_storefront_checkout_cart,
    bind_in_process_atomic_cart_checkout, in_process_atomic_cart_checkout_port,
};
#[cfg(feature = "server")]
pub use atomic_checkout_port::{
    AtomicCartCheckoutPricingResolver, CartCheckoutLineItemPricingUpdate, CartCheckoutPricingPlan,
};
#[cfg(feature = "server")]
pub use checkout_snapshot::{PrepareCartCheckoutSnapshotRequest, PreparedCartCheckoutSnapshot};
#[cfg(feature = "server")]
pub use dto::{
    AddCartLineItemInput, AddMarketplaceCartLineItemInput, AddMarketplaceCartLineItemResponse,
    CartAdjustmentResponse, CartDeliveryGroupResponse, CartLineFulfillmentRequirement,
    CartLineItemBindingSnapshot, CartLineItemResponse, CartMarketplaceLineSnapshot, CartResponse,
    CartShippingOptionSummary, CartShippingSelectionInput, CartStatus, CartTaxLineResponse,
    CreateCartInput, MarketplaceCartLineSnapshotInput, ParseFulfillmentRequirementError,
    SetCartAdjustmentInput, UpdateCartContextInput,
};
#[cfg(feature = "server")]
pub use entities::{
    cart as cart_entity, cart_adjustment, cart_line_item, cart_line_item_marketplace_snapshot,
    cart_line_item_translation, cart_shipping_selection, cart_tax_line,
};
#[cfg(feature = "server")]
pub use error::{CartError, CartResult};
#[cfg(feature = "server")]
pub use guarded_ports::guarded_cart_checkout_port as in_process_cart_checkout_port;
#[cfg(feature = "server")]
pub use guest_access::{
    GUEST_CART_TOKEN_COOKIE, GUEST_CART_TOKEN_HEADER, attach_transient_guest_token,
    current_guest_cart_token, guest_cart_claim, guest_cart_token_from_context,
    hash_guest_cart_token, issued_guest_cart_token, normalize_presented_guest_cart_token,
    prepare_guest_cart_metadata, record_issued_guest_cart_token, sanitize_guest_cart_metadata,
    take_transient_guest_token, verify_current_guest_cart_access, verify_guest_cart_token,
    with_guest_cart_request_scope,
};
#[cfg(feature = "server")]
pub use guest_access_http::GuestCartTokenExtractionError;
#[cfg(feature = "server")]
pub use marketplace_snapshot::{
    in_process_marketplace_cart_snapshot_command_port,
    in_process_marketplace_cart_snapshot_read_port,
};
#[cfg(feature = "server")]
pub use module::CartModule;
#[cfg(feature = "server")]
pub use owner_ports::{
    in_process_cart_checkout_identity_read_port, in_process_cart_checkout_transaction_port,
};
#[cfg(feature = "server")]
pub use ports::{
    CartCheckoutLifecycleRequest, CartCheckoutPort, CartCheckoutSnapshotRequest,
    CartContextUpdateRequest, CartPromotionKindRequest, CartPromotionPort, CartPromotionRequest,
    CartPromotionScopeRequest, CartStorefrontAddLineItemRequest, CartStorefrontCreateRequest,
    CartStorefrontLineItemPricingRequest, CartStorefrontPort, CartStorefrontReadRequest,
    CartStorefrontRemoveLineItemRequest, CartStorefrontRepriceRequest,
    in_process_cart_storefront_port,
};
#[cfg(feature = "server")]
pub use promotion_guard::guarded_cart_promotion_port as in_process_cart_promotion_port;
#[cfg(feature = "server")]
pub use rustok_cart_ports::CartCheckoutTransactionNativePort;
#[cfg(feature = "server")]
pub use rustok_cart_ports::{
    AddMarketplaceCartLineRequest, BindMarketplaceCartLineSnapshotRequest,
    ListMarketplaceCartLineSnapshotsRequest, MarketplaceCartSnapshotCommandPort,
    MarketplaceCartSnapshotReadPort,
};
#[cfg(feature = "server")]
pub use services::cart::{
    CartContextPricing, CartContextPricingPlan, CartLineItemPricingUpdate,
    CartPricingAdjustmentUpdate, CartPromotionPreview,
};
#[cfg(feature = "server")]
pub use services::{CartMarketplaceSnapshotService, CartService};

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;
