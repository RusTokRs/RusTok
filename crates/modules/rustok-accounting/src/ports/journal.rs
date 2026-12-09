use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::dto::{JournalTransactionResponse, PostJournalTransactionInput};

#[async_trait]
pub trait AccountingJournalPort: Send + Sync {
    /// Posts a balanced double-entry journal transaction.
    ///
    /// Validates that total debits equal total credits per currency.
    async fn post_transaction(
        &self,
        context: PortContext,
        input: PostJournalTransactionInput,
    ) -> Result<JournalTransactionResponse, PortError>;

    /// Creates an immutable reverse storno transaction for an existing transaction.
    async fn post_storno_reversal(
        &self,
        context: PortContext,
        original_transaction_id: Uuid,
        reason: Option<String>,
    ) -> Result<JournalTransactionResponse, PortError>;
}

/// Operational input for a tenant-configured debit/credit rule. Amounts are positive minor units.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostingRuleRequest {
    pub document_type: String,
    pub operation_type: String,
    pub document_id: Uuid,
    pub amounts: Vec<PostingRuleAmount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostingRuleAmount {
    pub amount_minor: i64,
    pub currency_code: String,
    pub party_id: Option<Uuid>,
    pub contract_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub warehouse_id: Option<Uuid>,
}
