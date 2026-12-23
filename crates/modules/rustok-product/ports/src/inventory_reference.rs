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
