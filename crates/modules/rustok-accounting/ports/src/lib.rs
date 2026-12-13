//! Published document posting contract owned by Accounting.

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[async_trait]
pub trait AccountingDocumentPostingPort: Send + Sync {
    /// Apply the tenant rule and return the committed journal ID.
    ///
    /// The caller supplies an authorized tenant and actor, a deadline and a stable
    /// idempotency key. Repeating the same document under that identity returns
    /// the original ID. Reusing the key for different input returns a conflict.
    /// A trusted service may supply the authenticated initiating user. A replay
    /// preserves the initiator from the first committed posting.
    async fn post_document(
        &self,
        context: PortContext,
        request: PostingRuleRequest,
        initiated_by: Option<Uuid>,
    ) -> Result<Uuid, PortError>;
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
