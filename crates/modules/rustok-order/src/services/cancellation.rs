//! Embedded cancellation effects executed under the Order status transaction.

use async_trait::async_trait;
use sea_orm::{DatabaseTransaction, FromQueryResult};
use serde_json::Value;
use uuid::Uuid;

use crate::OrderError;
use rustok_order_ports::{OrderCancellationLine, OrderCancellationScope};

/// Native query projection; never crosses the owner boundary.
#[derive(Debug, FromQueryResult)]
pub(super) struct OrderCancellationLineRow {
    pub id: Uuid,
    pub variant_id: Option<Uuid>,
    pub quantity: i32,
    pub metadata: Value,
}

impl From<OrderCancellationLineRow> for OrderCancellationLine {
    fn from(row: OrderCancellationLineRow) -> Self {
        Self {
            id: row.id,
            variant_id: row.variant_id,
            quantity: row.quantity,
            metadata: row.metadata,
        }
    }
}

/// An embedded effect participating in the Order transaction. No remote I/O, independent
/// transaction or trigger that performs the same mutation may coexist with this effect.
#[async_trait]
pub(crate) trait NativeOrderCancellationEffect: Send + Sync {
    type Error: From<OrderError> + Send;

    async fn apply(
        &self,
        txn: &DatabaseTransaction,
        scope: &OrderCancellationScope,
    ) -> Result<(), Self::Error>;
}
