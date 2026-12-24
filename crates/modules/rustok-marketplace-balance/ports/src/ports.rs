use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use std::sync::Arc;

use crate::dto::{
    ListMarketplaceSellerLedgerEntriesRequest, MarketplaceLedgerEntryListResponse,
    MarketplaceLedgerEntryResponse, MarketplaceLedgerReversalResponse,
    MarketplaceLedgerTransactionResponse, MarketplaceSellerBalanceResponse,
    MarketplaceSellerBalanceTransferResponse, PostMarketplaceLedgerReversalInput,
    PostMarketplaceOrderLedgerInput, PostMarketplaceSellerBalanceTransferInput,
    ReadMarketplaceOrderLedgerRequest, ReadMarketplaceSellerBalanceRequest,
    ReadMarketplaceSellerLedgerEntriesByIdsRequest, RebuildMarketplaceSellerBalanceInput,
};

#[async_trait]
pub trait MarketplaceLedgerReadPort: Send + Sync {
    async fn read_order_ledger(
        &self,
        context: PortContext,
        request: ReadMarketplaceOrderLedgerRequest,
    ) -> Result<MarketplaceLedgerTransactionResponse, PortError>;

    async fn list_seller_entries(
        &self,
        context: PortContext,
        request: ListMarketplaceSellerLedgerEntriesRequest,
    ) -> Result<MarketplaceLedgerEntryListResponse, PortError>;

    /// Exact bounded lookup; an adapter without this capability fails closed.
    async fn read_seller_entries_by_ids(
        &self,
        _context: PortContext,
        _request: ReadMarketplaceSellerLedgerEntriesByIdsRequest,
    ) -> Result<Vec<MarketplaceLedgerEntryResponse>, PortError> {
        Err(PortError::validation(
            "marketplace_ledger.exact_entry_read_not_supported",
            "marketplace ledger provider does not support exact seller entry selection",
        ))
    }

    async fn read_seller_balance(
        &self,
        _context: PortContext,
        _request: ReadMarketplaceSellerBalanceRequest,
    ) -> Result<MarketplaceSellerBalanceResponse, PortError> {
        Err(PortError::validation(
            "marketplace_ledger.seller_balance_not_supported",
            "marketplace ledger provider does not support seller balance projections",
        ))
    }
}

#[async_trait]
pub trait MarketplaceLedgerCommandPort: Send + Sync {
    async fn post_order_commissions(
        &self,
        context: PortContext,
        request: PostMarketplaceOrderLedgerInput,
    ) -> Result<MarketplaceLedgerTransactionResponse, PortError>;

    async fn post_financial_reversal(
        &self,
        _context: PortContext,
        _request: PostMarketplaceLedgerReversalInput,
    ) -> Result<MarketplaceLedgerReversalResponse, PortError> {
        Err(PortError::validation(
            "marketplace_ledger.reversal_not_supported",
            "marketplace ledger provider does not support financial reversals",
        ))
    }

    async fn post_seller_balance_transfer(
        &self,
        _context: PortContext,
        _request: PostMarketplaceSellerBalanceTransferInput,
    ) -> Result<MarketplaceSellerBalanceTransferResponse, PortError> {
        Err(PortError::validation(
            "marketplace_ledger.balance_transfer_not_supported",
            "marketplace ledger provider does not support seller balance transfers",
        ))
    }

    async fn rebuild_seller_balance(
        &self,
        _context: PortContext,
        _request: RebuildMarketplaceSellerBalanceInput,
    ) -> Result<MarketplaceSellerBalanceResponse, PortError> {
        Err(PortError::validation(
            "marketplace_ledger.seller_balance_rebuild_not_supported",
            "marketplace ledger provider does not support seller balance rebuilds",
        ))
    }
}

/// Read and command adapters selected together at the composition root.
#[derive(Clone)]
pub struct MarketplaceLedgerRuntime {
    read: Arc<dyn MarketplaceLedgerReadPort>,
    command: Arc<dyn MarketplaceLedgerCommandPort>,
}
impl MarketplaceLedgerRuntime {
    pub fn new(
        read: Arc<dyn MarketplaceLedgerReadPort>,
        command: Arc<dyn MarketplaceLedgerCommandPort>,
    ) -> Self {
        Self { read, command }
    }
    pub fn read_port(&self) -> Arc<dyn MarketplaceLedgerReadPort> {
        self.read.clone()
    }
    pub fn command_port(&self) -> Arc<dyn MarketplaceLedgerCommandPort> {
        self.command.clone()
    }
}
