//! Product-owned narrow stock-admission reference for Inventory readers.
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const VARIANT_INVENTORY_REFERENCE_READ_CLAIM: &str = "product.variant_inventory_reference.read";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductVariantInventoryReferenceRequest {
    pub variant_id: Uuid,
}

/// Current Product-owned identity and backorder policy; not a stock reservation,
/// publication assertion, or permission to mutate Product/Inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductVariantInventoryReference {
    pub tenant_id: Uuid,
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub inventory_policy: String,
}

#[async_trait]
pub trait ProductVariantInventoryReferenceReadPort: Send + Sync {
    async fn read_variant_inventory_reference(
        &self,
        context: PortContext,
        request: ProductVariantInventoryReferenceRequest,
    ) -> Result<ProductVariantInventoryReference, PortError>;
}

/// Minimal validated variant metadata for native transaction participants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantReference {
    pub variant_id: Uuid,
    pub product_id: Uuid,
    pub tenant_id: Uuid,
    pub sku: Option<String>,
    pub inventory_policy: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VariantLockLookup {
    Found(VariantReference),
    NotFound,
    ParentUnverified,
}

/// Native caller-owned transaction capability. The handle and error types are
/// supplied by the host; a wire provider cannot claim this transaction proof.
#[async_trait]
pub trait ProductVariantInventoryTransactionPort: Send + Sync {
    type Transaction: Sync;
    type StorageError: Send;

    /// Nonlocking lookup in the caller's current transaction. Used when a
    /// child lock may already be held, so the global lock order is preserved.
    async fn read_variant_reference_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<VariantReference>, Self::StorageError>;

    /// Nonlocking complete tenant scope for a bounded batch in that same transaction.
    async fn read_variant_references_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<Vec<VariantReference>, Self::StorageError>;

    /// Serialize current SKU/policy and prove the parent before child locks.
    async fn lock_variant_reference_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<VariantLockLookup, Self::StorageError>;
}
