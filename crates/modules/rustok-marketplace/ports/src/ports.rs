use crate::dto::*;
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use std::sync::Arc;

#[async_trait]
pub trait MarketplaceFinancialCommandPort: Send + Sync {
    async fn process_order_financials(
        &self,
        context: PortContext,
        request: ProcessMarketplaceOrderFinancialsInput,
    ) -> Result<ProcessMarketplaceOrderFinancialsResponse, PortError>;

    async fn process_financial_reversal(
        &self,
        _context: PortContext,
        _request: ProcessMarketplaceFinancialReversalInput,
    ) -> Result<ProcessMarketplaceFinancialReversalResponse, PortError> {
        Err(PortError::validation(
            "marketplace_financial.reversal_not_supported",
            "marketplace financial provider does not support append-only reversals",
        ))
    }
}

/// The root financial command provider selected separately from its owner runtime.
#[derive(Clone)]
pub struct MarketplaceFinancialProviderRuntime {
    command: Arc<dyn MarketplaceFinancialCommandPort>,
}
impl MarketplaceFinancialProviderRuntime {
    pub fn new(command: Arc<dyn MarketplaceFinancialCommandPort>) -> Self {
        Self { command }
    }
    pub fn command_port(&self) -> Arc<dyn MarketplaceFinancialCommandPort> {
        self.command.clone()
    }
}
