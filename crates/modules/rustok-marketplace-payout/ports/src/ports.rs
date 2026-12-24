use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use std::sync::Arc;

use crate::dto::{
    ListMarketplaceSellerPayoutsRequest, MarketplacePayoutListResponse, MarketplacePayoutResponse,
    ReadMarketplacePayoutRequest, ScheduleMarketplacePayoutInput,
};

#[async_trait]
pub trait MarketplacePayoutReadPort: Send + Sync {
    async fn read_payout(
        &self,
        context: PortContext,
        request: ReadMarketplacePayoutRequest,
    ) -> Result<MarketplacePayoutResponse, PortError>;

    async fn list_seller_payouts(
        &self,
        context: PortContext,
        request: ListMarketplaceSellerPayoutsRequest,
    ) -> Result<MarketplacePayoutListResponse, PortError>;
}

#[async_trait]
pub trait MarketplacePayoutCommandPort: Send + Sync {
    async fn schedule_payout(
        &self,
        context: PortContext,
        request: ScheduleMarketplacePayoutInput,
    ) -> Result<MarketplacePayoutResponse, PortError>;
}

/// One selected payout read and receipt-bound command pair.
#[derive(Clone)]
pub struct MarketplacePayoutRuntime {
    read: Arc<dyn MarketplacePayoutReadPort>,
    command: Arc<dyn MarketplacePayoutCommandPort>,
}
impl MarketplacePayoutRuntime {
    pub fn new(
        read: Arc<dyn MarketplacePayoutReadPort>,
        command: Arc<dyn MarketplacePayoutCommandPort>,
    ) -> Self {
        Self { read, command }
    }
    pub fn read_port(&self) -> Arc<dyn MarketplacePayoutReadPort> {
        self.read.clone()
    }
    pub fn command_port(&self) -> Arc<dyn MarketplacePayoutCommandPort> {
        self.command.clone()
    }
}
