use std::collections::HashSet;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    AddMarketplaceCartLineItemInput, AddMarketplaceCartLineItemResponse,
    CartMarketplaceLineSnapshot, CartResponse, MarketplaceCartLineSnapshotInput,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AddMarketplaceCartLineRequest {
    pub cart_id: Uuid,
    pub input: AddMarketplaceCartLineItemInput,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BindMarketplaceCartLineSnapshotRequest {
    pub cart_id: Uuid,
    pub cart_line_item_id: Uuid,
    pub snapshot: MarketplaceCartLineSnapshotInput,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ListMarketplaceCartLineSnapshotsRequest {
    pub cart_id: Uuid,
}

/// Owner-confirmed scope, including when the Cart has no marketplace lines.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarketplaceCartSnapshotReadResponse {
    pub tenant_id: Uuid,
    pub cart_id: Uuid,
    pub snapshots: Vec<CartMarketplaceLineSnapshot>,
}

impl MarketplaceCartSnapshotReadResponse {
    /// Adopt only a bounded, unique subset of the admitted prepared Cart lines.
    pub fn into_validated_snapshots(
        self,
        cart: &CartResponse,
    ) -> Result<Vec<CartMarketplaceLineSnapshot>, PortError> {
        let invalid = || {
            PortError::invariant_violation(
                "cart.invalid_marketplace_snapshot_projection",
                "Cart marketplace snapshot response does not match the admitted Cart",
            )
        };
        if self.tenant_id != cart.tenant_id
            || self.cart_id != cart.id
            || cart.tenant_id.is_nil()
            || cart.id.is_nil()
            || self.snapshots.len() > cart.line_items.len()
        {
            return Err(invalid());
        }
        let mut remaining: HashSet<_> = cart.line_items.iter().map(|line| line.id).collect();
        if remaining.len() != cart.line_items.len() || remaining.contains(&Uuid::nil()) {
            return Err(invalid());
        }
        if !self
            .snapshots
            .iter()
            .all(|snapshot| remaining.remove(&snapshot.cart_line_item_id))
        {
            return Err(invalid());
        }
        Ok(self.snapshots)
    }
}

#[async_trait]
pub trait MarketplaceCartSnapshotReadPort: Send + Sync {
    async fn list_marketplace_line_snapshots(
        &self,
        context: PortContext,
        request: ListMarketplaceCartLineSnapshotsRequest,
    ) -> Result<MarketplaceCartSnapshotReadResponse, PortError>;
}

#[async_trait]
pub trait MarketplaceCartSnapshotCommandPort: Send + Sync {
    async fn add_marketplace_line_item(
        &self,
        context: PortContext,
        request: AddMarketplaceCartLineRequest,
    ) -> Result<AddMarketplaceCartLineItemResponse, PortError>;

    async fn bind_marketplace_line_snapshot(
        &self,
        context: PortContext,
        request: BindMarketplaceCartLineSnapshotRequest,
    ) -> Result<CartMarketplaceLineSnapshot, PortError>;
}
