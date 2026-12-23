//! Product-owned structural reference proof for co-located extension writes.
//! No storage driver or remote transaction claim belongs to this contract.
use async_trait::async_trait;
use uuid::Uuid;

use crate::ProductVariantParentReference;

/// Exact tenant-owned Product identity, without document, price or stock data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductStructuralReference {
    pub tenant_id: Uuid,
    pub product_id: Uuid,
}

/// Borrow the caller's native transaction. Read proofs are nonlocking: the
/// native consumer's same-transaction composite FKs protect the admitted
/// references at commit. Source aggregate serialization is a separate
/// operation; Relations locks its source Product before relation rows, while
/// Bundles keeps its existing Bundle lock and avoids inverse Product locks.
#[async_trait]
pub trait ProductStructuralReferencePort: Send + Sync {
    type Transaction: Sync;
    type StorageError: Send;

    async fn read_product_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        product_id: Uuid,
    ) -> Result<Option<ProductStructuralReference>, Self::StorageError>;

    /// Verify both the Variant and its Product parent belong to the tenant.
    async fn read_variant_parent_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<ProductVariantParentReference>, Self::StorageError>;

    /// Hold the Product owner's source-group mutation lock to transaction
    /// completion. PostgreSQL uses NO KEY UPDATE, compatible with reciprocal
    /// target foreign-key checks. Unsupported storage fails closed.
    async fn lock_product_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        product_id: Uuid,
    ) -> Result<Option<ProductStructuralReference>, Self::StorageError>;
}
