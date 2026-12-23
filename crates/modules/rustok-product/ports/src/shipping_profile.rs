//! Product-owned Shipping Profile admission contract.
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};

#[async_trait]
pub trait ProductShippingProfilePort: Send + Sync {
    /// All normalized explicit slugs must be active in context.tenant_id.
    /// Authoritative unknown/inactive is NotFound; outages/configuration are retryable.
    async fn validate(&self, context: PortContext, slugs: Vec<String>) -> Result<(), PortError>;
}
