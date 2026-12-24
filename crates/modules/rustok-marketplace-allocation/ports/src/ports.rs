use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use std::sync::Arc;

use crate::dto::{
    AllocateMarketplaceOrderLinesInput, AllocateMarketplaceOrderLinesResponse,
    ListMarketplaceAllocationsByOrderRequest, ListMarketplaceAllocationsBySellerRequest,
    MarketplaceAllocationListResponse, MarketplaceOrderAllocationResponse,
    ReadMarketplaceAllocationByLineRequest,
};

#[async_trait]
pub trait MarketplaceAllocationReadPort: Send + Sync {
    async fn read_allocation_by_line(
        &self,
        context: PortContext,
        request: ReadMarketplaceAllocationByLineRequest,
    ) -> Result<MarketplaceOrderAllocationResponse, PortError>;

    async fn list_allocations_by_order(
        &self,
        context: PortContext,
        request: ListMarketplaceAllocationsByOrderRequest,
    ) -> Result<Vec<MarketplaceOrderAllocationResponse>, PortError>;

    async fn list_allocations_by_seller(
        &self,
        context: PortContext,
        request: ListMarketplaceAllocationsBySellerRequest,
    ) -> Result<MarketplaceAllocationListResponse, PortError>;
}

#[async_trait]
pub trait MarketplaceAllocationCommandPort: Send + Sync {
    async fn allocate_order_lines(
        &self,
        context: PortContext,
        request: AllocateMarketplaceOrderLinesInput,
    ) -> Result<AllocateMarketplaceOrderLinesResponse, PortError>;
}

/// Exact owner capabilities selected together at the composition root.
#[derive(Clone)]
pub struct MarketplaceAllocationRuntime {
    read: Arc<dyn MarketplaceAllocationReadPort>,
    command: Arc<dyn MarketplaceAllocationCommandPort>,
}
impl MarketplaceAllocationRuntime {
    pub fn new(
        read: Arc<dyn MarketplaceAllocationReadPort>,
        command: Arc<dyn MarketplaceAllocationCommandPort>,
    ) -> Self {
        Self { read, command }
    }
    pub fn read_port(&self) -> Arc<dyn MarketplaceAllocationReadPort> {
        self.read.clone()
    }
    pub fn command_port(&self) -> Arc<dyn MarketplaceAllocationCommandPort> {
        self.command.clone()
    }
}
