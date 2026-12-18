//! Embedded cancellation effects executed under the Order status transaction.

use async_trait::async_trait;
use sea_orm::{DatabaseTransaction, FromQueryResult};
use serde_json::Value;
use uuid::Uuid;

use crate::OrderError;

/// Complete, persisted Order facts captured under the cancellation lock.
#[derive(Debug)]
pub struct OrderCancellationScope {
    pub order_id: Uuid,
    pub tenant_id: Uuid,
    pub actor_id: Uuid,
    pub metadata: Value,
    pub lines: Vec<OrderCancellationLine>,
}

#[derive(Debug, FromQueryResult)]
pub struct OrderCancellationLine {
    pub id: Uuid,
    pub variant_id: Option<Uuid>,
    pub quantity: i32,
    pub metadata: Value,
}

/// An embedded effect participating in the Order transaction. No remote I/O, independent
/// transaction or trigger that performs the same mutation may coexist with this effect.
#[async_trait]
pub trait LocalOrderCancellationEffect: Send + Sync {
    type Error: From<OrderError> + Send;

    async fn apply(
        &self,
        txn: &DatabaseTransaction,
        scope: &OrderCancellationScope,
    ) -> Result<(), Self::Error>;
}
