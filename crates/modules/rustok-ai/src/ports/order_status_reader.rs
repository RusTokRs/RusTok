//! AI-owned read-only contract for optional Order enrichment.

#[cfg(feature = "order-status-reader")]
use std::sync::Arc;

use rust_decimal::Decimal;
#[cfg(feature = "order-status-reader")]
use rustok_api::HostRuntimeContext;
use rustok_api::{Permission, PortContext, PortError};
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AiOrderStatusSnapshot {
    pub order_id: Uuid,
    pub status: String,
    pub paid: bool,
    pub shipped: bool,
    pub delivered: bool,
    pub total_amount: Decimal,
}

#[async_trait::async_trait]
pub trait AiOrderStatusReader: Send + Sync {
    /// Read the tenant-scoped status for a trusted caller, not an actor supplied by a model.
    async fn read_order_status(
        &self,
        context: PortContext,
        permissions: &[Permission],
        order_id: Uuid,
    ) -> Result<AiOrderStatusSnapshot, PortError>;
}

#[cfg(feature = "order-status-reader")]
#[derive(Clone, Copy)]
pub struct SharedAiOrderStatusReaderFactory(
    pub fn(&HostRuntimeContext) -> Option<Arc<dyn AiOrderStatusReader>>,
);
