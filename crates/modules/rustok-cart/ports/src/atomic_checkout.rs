use std::sync::Arc;

use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

use crate::{
    CartCheckoutIdentityReadPort, CartCheckoutPort, CartPricingAdjustmentUpdate, CartResponse,
    CartStatus, MarketplaceCartSnapshotReadPort, PrepareCartCheckoutSnapshotRequest,
    PreparedCartCheckoutSnapshot, UpdateCartContextInput,
};

#[derive(Clone, Debug)]
pub struct CartCheckoutLineItemPricingUpdate {
    pub line_item_id: Uuid,
    pub variant_id: Uuid,
    pub quantity: i32,
    pub unit_price: Decimal,
    pub pricing_adjustment: Option<CartPricingAdjustmentUpdate>,
}

#[derive(Clone, Debug)]
pub struct CartCheckoutPricingPlan {
    pub currency_code: String,
    pub effective_region_id: Option<Uuid>,
    pub cart_channel_id: Option<Uuid>,
    pub cart_channel_slug: Option<String>,
    pub effective_locale_code: Option<String>,
    pub line_items: Vec<CartCheckoutLineItemPricingUpdate>,
}

/// Consumer-owned read boundary used by the cart checkout owner after the
/// durable operation lease exists but before the cart compare-and-set lock.
#[async_trait]
pub trait AtomicCartCheckoutPricingResolver: Send + Sync {
    async fn resolve_checkout_pricing(
        &self,
        tenant_id: Uuid,
        cart: &CartResponse,
        request: &PrepareCartCheckoutSnapshotRequest,
    ) -> Result<CartCheckoutPricingPlan, PortError>;
}

/// One opaque, request-bound atomic Cart preparation handle. It is not a
/// database capability and must not expose native owner services.
#[async_trait]
pub trait AtomicCartCheckoutHandle: Send + Sync {
    fn cart_id(&self) -> Uuid;
    async fn prepare(
        &self,
        tenant_id: Uuid,
        allow_existing_lock: bool,
    ) -> Result<PreparedCartCheckoutSnapshot, PortError>;
    async fn read_snapshot(
        &self,
        tenant_id: Uuid,
    ) -> Result<PreparedCartCheckoutSnapshot, PortError>;
}

pub struct AtomicCartCheckoutBinding {
    pub port: Arc<dyn CartCheckoutPort>,
    pub handle: Arc<dyn AtomicCartCheckoutHandle>,
}

pub struct StorefrontCheckoutCartBinding {
    pub atomic: AtomicCartCheckoutBinding,
    pub identity_read_port: Arc<dyn CartCheckoutIdentityReadPort>,
    pub marketplace_snapshot_read_port: Arc<dyn MarketplaceCartSnapshotReadPort>,
}

/// After buyer admission, a single selected owner binds preparation,
/// lifecycle, identity and marketplace snapshot reads from that same owner.
pub trait AdmittedStorefrontCheckoutCart: Send + Sync {
    fn cart(&self) -> &CartResponse;
    fn bind_atomic_checkout(
        self: Box<Self>,
        input: UpdateCartContextInput,
        pricing_resolver: Arc<dyn AtomicCartCheckoutPricingResolver>,
    ) -> StorefrontCheckoutCartBinding;
}

/// Host-selected Cart checkout admission capability. No native fallback is
/// permitted in a Commerce consumer when this binding is withdrawn.
#[async_trait]
pub trait StorefrontCheckoutAdmissionPort: Send + Sync {
    async fn admit_storefront_checkout_cart(
        &self,
        context: PortContext,
        cart_id: Uuid,
    ) -> Result<Box<dyn AdmittedStorefrontCheckoutCart>, PortError>;
}

/// Check an owner-supplied immutable snapshot before a consumer checkpoints
/// it or uses it to construct payment, order or inventory effects. The
/// existing owner hash algorithm is unchanged; hashes are not rewritten here.
pub fn validate_atomic_checkout_snapshot(
    snapshot: &PreparedCartCheckoutSnapshot,
    tenant_id: Uuid,
    cart_id: Uuid,
) -> Result<(), PortError> {
    let status = CartStatus::parse(snapshot.status.as_str());
    if tenant_id.is_nil()
        || cart_id.is_nil()
        || snapshot.cart.tenant_id != tenant_id
        || snapshot.cart.id != cart_id
        || !matches!(
            status,
            Some(CartStatus::CheckingOut | CartStatus::Completed)
        )
        || snapshot.cart.status != snapshot.status
        || snapshot.locked != (status == Some(CartStatus::CheckingOut))
        || snapshot.snapshot_hash.trim().is_empty()
        || snapshot.projection_hash.trim().is_empty()
        || snapshot.subtotal != snapshot.cart.subtotal_amount
        || snapshot.discount_total != snapshot.cart.adjustment_total
        || snapshot.tax_total != snapshot.cart.tax_total
        || snapshot.total != snapshot.cart.total_amount
    {
        return Err(PortError::invariant_violation(
            "cart.atomic_checkout_snapshot_mismatch",
            "Cart returned a snapshot outside the admitted checkout scope",
        ));
    }
    Ok(())
}
