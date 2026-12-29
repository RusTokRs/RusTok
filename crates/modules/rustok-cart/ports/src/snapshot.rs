use crate::{CartDeliveryGroupResponse, CartResponse, UpdateCartContextInput};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Immutable, transport-neutral checkout snapshot owned by the cart module.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreparedCartCheckoutSnapshot {
    pub cart: CartResponse,
    pub shipping_address: Option<Value>,
    pub billing_address: Option<Value>,
    pub subtotal: Decimal,
    pub discount_total: Decimal,
    pub tax_total: Decimal,
    pub total: Decimal,
    pub snapshot_hash: String,
    pub projection_hash: String,
    pub status: String,
    pub locked: bool,
    pub delivery_groups: Vec<CartDeliveryGroupResponse>,
    pub tax_context: Option<Value>,
    pub updated_at: chrono::DateTime<chrono::FixedOffset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepareCartCheckoutSnapshotRequest {
    pub cart_id: Uuid,
    pub input: UpdateCartContextInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompleteCartCheckoutRequest {
    pub cart_id: Uuid,
    pub order_id: Uuid,
}
