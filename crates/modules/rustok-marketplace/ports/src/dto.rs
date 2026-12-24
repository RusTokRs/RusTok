use chrono::{DateTime, FixedOffset};
use rustok_marketplace_balance_ports::{
    MarketplaceLedgerReversalResponse, MarketplaceLedgerTransactionResponse,
    PostMarketplaceLedgerReversalInput,
};
use rustok_marketplace_commission_ports::AssessMarketplaceOrderCommissionsResponse;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ProcessMarketplaceOrderFinancialsInput {
    pub order_id: Uuid,
    pub assessed_at: DateTime<FixedOffset>,
    pub posted_at: DateTime<FixedOffset>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ProcessMarketplaceOrderFinancialsResponse {
    pub order_id: Uuid,
    pub commission: AssessMarketplaceOrderCommissionsResponse,
    pub ledger: MarketplaceLedgerTransactionResponse,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ProcessMarketplaceFinancialReversalInput {
    pub reversal: PostMarketplaceLedgerReversalInput,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ProcessMarketplaceFinancialReversalResponse {
    pub order_id: Uuid,
    pub reversal: MarketplaceLedgerReversalResponse,
}
