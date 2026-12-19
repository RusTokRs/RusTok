use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{OrderChangeResponse, OrderResponse, OrderReturnResponse};

/// Transport-neutral order-owner boundary for complete order and post-order projection reads.
#[async_trait]
pub trait OrderReadPort: Send + Sync {
    /// Saved SKU/quantity bindings only; the complete nonempty batch must belong to one
    /// tenant-owned Order. There is no default implementation or embedded fallback.
    async fn read_order_line_inventory_bindings(
        &self,
        context: PortContext,
        request: ReadOrderLineInventoryBindingsRequest,
    ) -> Result<OrderLineInventoryBindingsSnapshot, PortError>;

    async fn read_order_projection(
        &self,
        context: PortContext,
        request: ReadOrderProjectionRequest,
    ) -> Result<OrderResponse, PortError>;

    async fn list_order_projections(
        &self,
        context: PortContext,
        request: ListOrderProjectionsRequest,
    ) -> Result<OrderProjectionPage, PortError>;

    async fn read_order_return_projection(
        &self,
        context: PortContext,
        request: ReadOrderReturnProjectionRequest,
    ) -> Result<OrderReturnResponse, PortError>;

    async fn list_order_return_projections(
        &self,
        context: PortContext,
        request: ListOrderReturnProjectionsRequest,
    ) -> Result<OrderReturnProjectionPage, PortError>;

    async fn read_order_change_projection(
        &self,
        context: PortContext,
        request: ReadOrderChangeProjectionRequest,
    ) -> Result<OrderChangeResponse, PortError>;

    async fn list_order_change_projections(
        &self,
        context: PortContext,
        request: ListOrderChangeProjectionsRequest,
    ) -> Result<OrderChangeProjectionPage, PortError>;
}

/// Maximum number of distinct saved Order lines in one inventory-binding read.
pub const MAX_ORDER_LINE_INVENTORY_BINDINGS: usize = 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadOrderLineInventoryBindingsRequest {
    pub order_id: Uuid,
    pub order_line_item_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrderLineInventoryBinding {
    pub order_line_item_id: Uuid,
    /// Null explicitly means SKU-less. Omitting this field is an incomplete owner reply.
    #[serde(deserialize_with = "deserialize_saved_variant_id")]
    pub variant_id: Option<Uuid>,
    pub quantity: i32,
}

fn deserialize_saved_variant_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Uuid>, D::Error> {
    // A custom deserializer makes field presence mandatory while retaining explicit null.
    // Serde's ordinary Option default would otherwise silently turn omission into SKU-less.
    Option::<Uuid>::deserialize(deserializer)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrderLineInventoryBindingsSnapshot {
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub items: Vec<OrderLineInventoryBinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadOrderProjectionRequest {
    pub order_id: Uuid,
    pub tenant_default_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListOrderProjectionsRequest {
    pub page: u64,
    pub per_page: u64,
    pub status: Option<String>,
    pub customer_id: Option<Uuid>,
    pub tenant_default_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderProjectionPage {
    pub items: Vec<OrderResponse>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadOrderReturnProjectionRequest {
    pub return_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListOrderReturnProjectionsRequest {
    pub page: u64,
    pub per_page: u64,
    pub order_id: Option<Uuid>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderReturnProjectionPage {
    pub items: Vec<OrderReturnResponse>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadOrderChangeProjectionRequest {
    pub change_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListOrderChangeProjectionsRequest {
    pub page: u64,
    pub per_page: u64,
    pub order_id: Option<Uuid>,
    pub status: Option<String>,
    pub change_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderChangeProjectionPage {
    pub items: Vec<OrderChangeResponse>,
    pub total: u64,
}
