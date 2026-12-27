//! Owner-defined Inventory contracts; no Inventory runtime or storage.

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

mod public_channel;
pub use public_channel::{
    extract_allowed_channel_slugs, is_allowlist_visible_for_public_channel,
    is_metadata_visible_for_public_channel, normalize_public_channel_slug,
};

/// Maximum real SKUs on one Product storefront detail.
pub const MAX_STOREFRONT_STOCK_VARIANTS: usize = 256;
/// Use only with a host-admitted tenant and public channel, never a browser-supplied override.
pub const STOREFRONT_STOCK_READ_CLAIM: &str = "inventory.storefront_stock.read";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorefrontStockRequest {
    pub product_id: Uuid,
    pub variant_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorefrontVariantStock {
    pub variant_id: Uuid,
    /// Signed physical quantity: stocked minus reserved in visible, active locations.
    pub available_quantity: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorefrontStockSnapshot {
    pub product_id: Uuid,
    pub items: Vec<StorefrontVariantStock>,
}

/// Owner read of physical storefront stock, not orderability or a reservation.
/// The selected Product owner must prove all SKU identities for this Product.
/// Each success covers the exact requested SKUs in order. A proven zero is
/// distinct from missing stock identity, incomplete coverage or unavailability.
#[async_trait]
pub trait StorefrontStockReadPort: Send + Sync {
    async fn read_storefront_stock(
        &self,
        context: PortContext,
        request: StorefrontStockRequest,
    ) -> Result<StorefrontStockSnapshot, PortError>;
}

/// Transport-neutral owner boundary for checkout/storefront inventory availability and legacy
/// quantity-based reservations.
///
/// New reservation consumers must use [`InventoryReservationIdentityPort`]. The quantity-based
/// mutation methods remain temporarily for the proved anonymous compatibility pool only. They
/// refuse Cart/Order/line selectors and cannot mutate keyed allocations. These operations are
/// non-idempotent: a transport key is not a durable receipt or permission for automatic replay.
#[async_trait]
pub trait InventoryReservationPort: Send + Sync {
    async fn check_availability(
        &self,
        context: PortContext,
        request: InventoryAvailabilityRequest,
    ) -> Result<InventoryAvailabilitySnapshot, PortError>;

    async fn reserve_inventory(
        &self,
        context: PortContext,
        request: InventoryReservationRequest,
    ) -> Result<InventoryReservationSnapshot, PortError>;

    async fn release_inventory_reservation(
        &self,
        context: PortContext,
        request: InventoryReservationReleaseRequest,
    ) -> Result<InventoryReservationReleaseSnapshot, PortError>;
}

/// Owner boundary for durable, replay-safe inventory reservations.
///
/// `reservation_id` and `external_id` together identify one logical reservation. Repeating the
/// same reserve request returns the existing reservation. Reusing either identity for another
/// variant, quantity, line item or location fails closed. Release only affects the exact row within the requested tenant and variant.
/// Initial allocation honors the effective `PortContext.channel` visibility of stock locations.
/// A matching replay returns its original allocation, not a new eligibility proof or a second
/// allocation. In particular, release/replay never relocates stock after visibility changes.
#[async_trait]
pub trait InventoryReservationIdentityPort: Send + Sync {
    async fn reserve_inventory_by_identity(
        &self,
        context: PortContext,
        request: InventoryIdentityReservationRequest,
    ) -> Result<InventoryIdentityReservationSnapshot, PortError>;

    /// Releases only the exact original allocation. An exact replay reports
    /// zero newly released units only when the owner has a matching receipt.
    async fn release_inventory_by_identity(
        &self,
        context: PortContext,
        request: InventoryIdentityReservationReleaseRequest,
    ) -> Result<InventoryIdentityReservationReleaseSnapshot, PortError>;

    /// Permanently closes the exact identity only if it never allocated stock.
    /// An existing allocation is reported without touching it. Once closed,
    /// neither the original UUID nor the same variant/external key can reserve.
    async fn retire_unallocated_inventory_by_identity(
        &self,
        context: PortContext,
        request: InventoryIdentityReservationRetirementRequest,
    ) -> Result<InventoryIdentityReservationRetirement, PortError>;

    /// Atomically rebinds existing checkout allocations to their immutable Order lines.
    /// This does not allocate, release, consume or relocate stock. Exact replay is a no-op.
    async fn adopt_inventory_by_identity(
        &self,
        context: PortContext,
        request: InventoryIdentityReservationAdoptionRequest,
    ) -> Result<InventoryIdentityReservationAdoptionSnapshot, PortError>;
}

/// Two capabilities admitted by a composition root for one checkout stock
/// authority. The host selects the pair together; callers must not synthesize
/// an identity write provider from an unrelated availability reader.
/// This is a trusted composition carrier, not a remote transaction promise.
#[derive(Clone)]
pub struct InventoryCheckoutPorts {
    availability: std::sync::Arc<dyn InventoryReservationPort>,
    reservations: std::sync::Arc<dyn InventoryReservationIdentityPort>,
}

impl InventoryCheckoutPorts {
    pub fn new(
        availability: std::sync::Arc<dyn InventoryReservationPort>,
        reservations: std::sync::Arc<dyn InventoryReservationIdentityPort>,
    ) -> Self {
        Self {
            availability,
            reservations,
        }
    }

    pub fn availability_port(&self) -> std::sync::Arc<dyn InventoryReservationPort> {
        self.availability.clone()
    }

    pub fn reservation_port(&self) -> std::sync::Arc<dyn InventoryReservationIdentityPort> {
        self.reservations.clone()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryAvailabilityRequest {
    pub variant_id: Uuid,
    pub requested_quantity: i32,
    pub channel_slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryReservationRequest {
    pub variant_id: Uuid,
    pub quantity: i32,
    /// Nonempty identity selectors refuse; use InventoryReservationIdentityPort instead.
    pub cart_id: Option<Uuid>,
    /// Nonempty identity selectors refuse; this command only targets the anonymous pool.
    pub line_item_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryReservationReleaseRequest {
    pub variant_id: Uuid,
    pub quantity: i32,
    /// Nonempty identity selectors refuse; use InventoryReservationIdentityPort instead.
    pub order_id: Option<Uuid>,
    /// Nonempty identity selectors refuse; no keyed allocation is released by quantity.
    pub line_item_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InventoryIdentityReservationRequest {
    pub reservation_id: Uuid,
    pub external_id: String,
    pub variant_id: Uuid,
    pub quantity: i32,
    pub line_item_id: Option<Uuid>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryIdentityReservationReleaseRequest {
    /// Variant expected by the caller; checked before the owner mutates stock.
    pub variant_id: Uuid,
    pub reservation_id: Uuid,
    pub external_id: String,
    /// Original allocated quantity, not a partial release amount.
    pub expected_quantity: i32,
    /// Exact location when the caller already has an allocation receipt.
    pub expected_location_id: Option<Uuid>,
    /// Exact current line when release is authorized only before a handoff.
    pub expected_line_item_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryIdentityReservationRetirementRequest {
    pub variant_id: Uuid,
    pub reservation_id: Uuid,
    pub external_id: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InventoryIdentityReservationRetirement {
    RetiredUnallocated,
    AllocationExists,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryAvailabilitySnapshot {
    pub variant_id: Uuid,
    pub requested_quantity: i32,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryReservationSnapshot {
    pub variant_id: Uuid,
    pub reserved_quantity: i32,
    pub available_quantity: i32,
    pub in_stock: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryReservationReleaseSnapshot {
    pub variant_id: Uuid,
    pub released_quantity: i32,
    pub available_quantity: i32,
    pub in_stock: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryIdentityReservationSnapshot {
    pub reservation_id: Uuid,
    pub external_id: String,
    pub variant_id: Uuid,
    pub location_id: Uuid,
    pub reserved_quantity: i32,
    pub available_quantity: i32,
    pub in_stock: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryIdentityReservationReleaseSnapshot {
    pub reservation_id: Uuid,
    pub external_id: String,
    pub variant_id: Uuid,
    pub location_id: Uuid,
    pub released_quantity: i32,
    pub available_quantity: i32,
    pub in_stock: bool,
}

/// The owner-local adoption batch is bounded independently of any transport envelope.
pub const MAX_RESERVATION_ADOPTION_ITEMS: usize = 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryIdentityReservationAdoptionItem {
    pub reservation_id: Uuid,
    pub external_id: String,
    pub variant_id: Uuid,
    pub quantity: i32,
    /// The saved allocation location, not a location selector or a relocation request.
    pub location_id: Uuid,
    pub cart_line_item_id: Uuid,
    pub order_line_item_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryIdentityReservationAdoptionRequest {
    pub checkout_operation_id: Uuid,
    pub cart_id: Uuid,
    pub order_id: Uuid,
    pub items: Vec<InventoryIdentityReservationAdoptionItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryIdentityReservationAdoptionSnapshot {
    pub checkout_operation_id: Uuid,
    pub cart_id: Uuid,
    pub order_id: Uuid,
    /// Complete validated bindings, in request order, returned only after owner commit.
    pub items: Vec<InventoryIdentityReservationAdoptionItem>,
}

/// One native checkout-cancellation authority. All operations borrow the
/// Order owner's current transaction; the caller retains its cancellation
/// lock and commits or rolls back Order, Commerce journal and Inventory facts
/// together. No wire provider can supply this transaction capability.
#[async_trait]
pub trait InventoryCheckoutCancellationTransactionPort: Send + Sync {
    type Transaction: Sync;

    /// Fresh tracked cancellation admission only. The owner must still prove
    /// the saved batch under locks; SKU-less requests require residual proof.
    fn supports_tracked_cancellation(&self) -> bool;

    async fn release_adopted_checkout_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        adoption: InventoryIdentityReservationAdoptionRequest,
    ) -> Result<(), PortError>;

    async fn release_compensating_checkout_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        adoption: InventoryIdentityReservationAdoptionRequest,
        cart_bound: &std::collections::BTreeSet<Uuid>,
    ) -> Result<(), PortError>;

    /// Return only the exact positively verified reservation IDs already
    /// assigned to Order. All remaining IDs must still be active Cart holds.
    async fn verify_checkout_adoptions_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        adoption: InventoryIdentityReservationAdoptionRequest,
    ) -> Result<std::collections::BTreeSet<Uuid>, PortError>;

    /// Prove no residual active allocations for the complete locked Order
    /// line cohort, including SKU-less orders. Absence is not inferred from
    /// empty Commerce journal rows.
    async fn require_no_active_order_line_reservations(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        order_line_ids: &[Uuid],
    ) -> Result<(), PortError>;
}

pub type InventoryCheckoutCancellationNativePort<T> =
    std::sync::Arc<dyn InventoryCheckoutCancellationTransactionPort<Transaction = T>>;

/// Maximum number of selected items in one return restock.
pub const MAX_RETURN_RESTOCK_ITEMS: usize = 1024;

/// One operator-selected return item, bound to its immutable Order-owned SKU.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReturnRestockLine {
    pub return_item_id: Uuid,
    pub return_id: Uuid,
    pub order_line_item_id: Uuid,
    /// None is an explicit SKU-less saved Order binding, never lookup failure.
    pub variant_id: Option<Uuid>,
    pub quantity: i32,
}

/// Exactly one outcome per requested return item. Correlate by UUID, not vector position.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReturnRestockOutcome {
    pub restocked: Vec<(Uuid, i32)>,
    pub already_restocked: Vec<Uuid>,
    pub untracked: Vec<Uuid>,
}

/// Restock completed, operator-selected return items against the owner's saved allocations.
///
/// The port accepts only owner-correlated Order facts. Tenant and write admission come from
/// `context`; callers enforce its deadline. Each return-item UUID is a durable identity.
/// Exact replay has no stock or event effects; changed bindings or quantities are refused.
/// After an uncertain response, reuse the original return-item identities and quantities.
#[async_trait]
pub trait InventoryReturnRestockPort: Send + Sync {
    /// Composition-time ability to admit fresh tracked restock. This is not a
    /// reservation, tenant proof, or guarantee of a successful stock mutation.
    /// An already completed return may still need exact receipt recovery; callers
    /// must not use this flag to suppress a recovery call to the selected owner.
    fn supports_tracked_restock(&self) -> bool;

    async fn restock(
        &self,
        context: PortContext,
        lines: &[ReturnRestockLine],
    ) -> Result<ReturnRestockOutcome, PortError>;
}

/// Inventory's admission check before a shipment, cancellation or reopening may reach a carrier.
///
/// The caller supplies the saved Order binding and Fulfillment progress, not fresh eligibility.
/// Success persists no stock, proof or receipt and does not reserve availability. The same
/// Inventory owner must recheck the batch inside the subsequent embedded movement transaction.
/// A successful check alone is not permission to apply stock effects through a different owner.
#[async_trait]
pub trait InventoryShipmentPreparationPort: Send + Sync {
    async fn validate(
        &self,
        context: &PortContext,
        batch: &ShipmentStockBatch,
        action: ShipmentStockAction,
    ) -> Result<(), PortError>;
}

/// Native shipment movement and its preparation belong to one selected
/// Inventory authority. The host supplies the transaction handle type; this
/// is not a remotely callable transaction or a new transaction boundary.
#[async_trait]
pub trait InventoryShipmentTransactionPort: InventoryShipmentPreparationPort {
    type Transaction: Sync;

    /// Recheck the exact batch and apply stock, provenance and Events through
    /// the caller's existing transaction. Never open or commit a transaction.
    /// The caller must roll back on any failure, including a later failure.
    async fn apply_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        batch: &ShipmentStockBatch,
        action: ShipmentStockAction,
    ) -> Result<(), PortError>;
}

/// Preparation and movement cannot be independently selected by the consumer.
pub type InventoryShipmentNativePort<T> =
    std::sync::Arc<dyn InventoryShipmentTransactionPort<Transaction = T>>;

pub const MAX_SHIPMENT_STOCK_ITEMS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShipmentStockAction {
    Ship,
    Restore,
    Reconsume,
}

/// Consumer-owned locked progress and the selected Order's saved nullable SKU, not fresh eligibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShipmentStockLine {
    pub fulfillment_item_id: Uuid,
    pub order_line_item_id: Uuid,
    pub variant_id: Option<Uuid>,
    pub fulfillment_quantity: i32,
    pub shipped_quantity: i32,
    pub delivered_quantity: i32,
    pub quantity: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShipmentStockBatch {
    pub order_id: Uuid,
    pub fulfillment_id: Uuid,
    pub lines: Vec<ShipmentStockLine>,
}
