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
    /// Read the tenant-scoped status for a trusted caller. The model cannot supply an actor.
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

/// Key in the reviewed composition. This is independent of module membership.
pub const ORDER_STATUS_DEFAULT: &str = "ai.order_status";

/// Resolve AI-owned intent independently of Order availability or user grants.
pub fn order_status_enabled(
    settings: Option<&serde_json::Value>,
    default_enabled: bool,
) -> Result<bool, PortError> {
    let invalid = || {
        PortError::unavailable(
            "ai_order.settings_invalid",
            "AI Order status settings are invalid",
        )
    };
    let Some(settings) = settings else {
        return Ok(default_enabled);
    };
    let fields = settings.as_object().ok_or_else(invalid)?;
    match fields.get("order_status").map(serde_json::Value::as_str) {
        None | Some(Some("inherit")) => Ok(default_enabled),
        Some(Some("enabled")) => Ok(true),
        Some(Some("disabled")) => Ok(false),
        _ => Err(invalid()),
    }
}
