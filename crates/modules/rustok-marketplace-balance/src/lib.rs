//! # RusToK Marketplace Balance
//!
//! Native module owner for Marketplace Family seller balances, escrow holds, and ledger postings.
//! Maintains double-entry seller sub-ledger accounting, escrow bucket transitions, and financial reversals.

#![deny(clippy::float_arithmetic)]

#[cfg(feature = "server")]
mod balance;
#[cfg(feature = "server")]
mod balance_transfer;
#[cfg(feature = "server")]
mod receipts;
#[cfg(feature = "server")]
mod reversal;
#[cfg(all(test, feature = "server"))]
mod tests;

#[cfg(feature = "server")]
pub mod accounting_bridge;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod service;

#[cfg(feature = "server")]
pub use accounting_bridge::{
    ACCOUNT_COMMISSION_REVENUE, ACCOUNT_MARKETPLACE_CLEARING, ACCOUNT_SELLER_PAYABLE,
    MarketplaceAccountingBridge,
};
#[cfg(feature = "server")]
pub use dto::{
    ListMarketplaceSellerLedgerEntriesRequest, MAX_LEDGER_BALANCE_TRANSFER_LINES,
    MAX_LEDGER_ENTRIES_BY_IDS, MAX_LEDGER_ENTRIES_PER_PAGE, MAX_LEDGER_REVERSAL_LINES,
    MarketplaceLedgerAccountCode, MarketplaceLedgerEntryDirection,
    MarketplaceLedgerEntryListResponse, MarketplaceLedgerEntryResponse,
    MarketplaceLedgerReversalEntryResponse, MarketplaceLedgerReversalKind,
    MarketplaceLedgerReversalLineInput, MarketplaceLedgerReversalResponse,
    MarketplaceLedgerTransactionResponse, MarketplaceLedgerTransactionStatus,
    MarketplaceSellerBalanceBucket, MarketplaceSellerBalanceResponse,
    MarketplaceSellerBalanceTransferKind, MarketplaceSellerBalanceTransferLineInput,
    MarketplaceSellerBalanceTransferLineResponse, MarketplaceSellerBalanceTransferResponse,
    MarketplaceSellerPayableBalanceResponse, PostMarketplaceLedgerReversalInput,
    PostMarketplaceOrderLedgerInput, PostMarketplaceSellerBalanceTransferInput,
    ReadMarketplaceOrderLedgerRequest, ReadMarketplaceSellerBalanceRequest,
    ReadMarketplaceSellerLedgerEntriesByIdsRequest, RebuildMarketplaceSellerBalanceInput,
};
#[cfg(feature = "server")]
pub use error::{MarketplaceLedgerError, MarketplaceLedgerResult};
#[cfg(feature = "server")]
pub use module::{Marketplace_balanceModule, MarketplaceBalanceModule};
#[cfg(feature = "server")]
pub use ports::{
    MarketplaceLedgerCommandPort, MarketplaceLedgerReadPort, MarketplaceLedgerRuntime,
    in_process_marketplace_ledger_command_port, in_process_marketplace_ledger_runtime,
};
#[cfg(feature = "server")]
pub use service::MarketplaceLedgerService;

#[cfg(feature = "server")]
pub type MarketplaceBalanceError = MarketplaceLedgerError;
#[cfg(feature = "server")]
pub type MarketplaceBalanceResult<T> = MarketplaceLedgerResult<T>;
#[cfg(feature = "server")]
pub type MarketplaceBalanceService = MarketplaceLedgerService;

#[cfg(all(test, feature = "server"))]
mod contract_tests;
