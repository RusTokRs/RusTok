use std::sync::Arc;

use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{Permission, PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::OrderResponse;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrderStatusRequest {
    pub order_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OrderStatusSnapshot {
    pub order_id: Uuid,
    pub status: String,
    pub paid: bool,
    pub shipped: bool,
    pub delivered: bool,
    pub total_amount: Decimal,
}

impl OrderStatusSnapshot {
    pub fn from_response(response: &OrderResponse) -> Self {
        Self {
            order_id: response.id,
            status: response.status.clone(),
            paid: response.paid_at.is_some(),
            shipped: response.shipped_at.is_some(),
            delivered: response.delivered_at.is_some(),
            total_amount: response.total_amount,
        }
    }
}

/// Live status enrichment for a trusted caller with tenant-wide Order read access.
///
/// `admitted_permissions` is the trusted caller's permission ceiling, not a
/// standalone grant. The owner rechecks persisted grants and role before
/// reading and before returning the tenant-scoped Order. Both the admitted
/// and current persisted grants must independently allow tenant-wide access.
/// This contract lacks authenticated original role/row-scope evidence, so
/// the admitted ceiling must itself contain an explicit Order staff
/// capability (such as `orders:manage`), not merely `orders:read` paired
/// with a current role or agent label. Own-row access never authorizes it.
#[async_trait]
pub trait TenantOrderStatusReadPort: Send + Sync {
    async fn read_tenant_order_status(
        &self,
        context: PortContext,
        admitted_permissions: &[Permission],
        request: OrderStatusRequest,
    ) -> Result<OrderStatusSnapshot, PortError>;
}

/// Optional trusted deployment adapter for this narrow Order projection.
#[derive(Clone)]
pub struct SharedTenantOrderStatusReader(pub Arc<dyn TenantOrderStatusReadPort>);
