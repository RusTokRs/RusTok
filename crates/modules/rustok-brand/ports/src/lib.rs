//! Brand owner reference admission contracts, independent of storage.

use async_trait::async_trait;
use rustok_api::PortError;
use uuid::Uuid;

/// Active references admitted by the selected Brand owner in the caller's transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrandReferenceAdmission {
    pub tenant_id: Uuid,
    pub brand_ids: Vec<Uuid>,
}

/// Same-transaction owner proof. Tx is supplied by the native host, not this package.
/// The provider must hold a fence against Brand deletion and deactivation until
/// the caller commits or rolls back. It may return a subset for invalid references.
#[async_trait]
pub trait BrandReferenceReadPort<Tx>: Send + Sync {
    async fn validate_brand_ids_in(
        &self,
        transaction: &Tx,
        tenant_id: Uuid,
        brand_ids: &[Uuid],
    ) -> Result<BrandReferenceAdmission, PortError>;
}
