//! Published document and raw journal contracts owned by Accounting.

pub mod annotations;
pub use annotations::*;
pub mod journal;
pub mod journal_dto;
pub mod journal_validation;
pub use journal::*;
pub use journal_dto::*;
pub use journal_validation::*;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Tenant rule operation reserved for linked refunds.
pub const LINKED_REFUND_OPERATION: &str = "linked_refund";

/// Tenant rule operation reserved for confirmed linked chargeback principal.
pub const LINKED_CHARGEBACK_OPERATION: &str = "linked_chargeback";

/// Tenant rule operations for the nonzero components of a linked settlement.
pub const SETTLEMENT_NET_RULE: &str = "settlement_net";
pub const SETTLEMENT_PROVIDER_FEE_RULE: &str = "settlement_provider_fee";
pub const SETTLEMENT_MARKETPLACE_FEE_RULE: &str = "settlement_marketplace_fee";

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

    /// Apply the linked-refund rule against a committed, single-amount capture
    /// posted by this service and tenant. The original is not reversed. The
    /// owner atomically limits cumulative refunds and chargebacks to the captured amount.
    /// Use a stable key per refund; replay preserves the first journal ID and
    /// initiator. Providers without this capability must fail closed.
    async fn post_linked_refund(
        &self,
        _context: PortContext,
        _request: LinkedRefundRequest,
        _initiated_by: Option<Uuid>,
    ) -> Result<Uuid, PortError> {
        Err(PortError::unavailable(
            "accounting.linked_refund_unavailable",
            "The Accounting provider does not support linked refunds",
        ))
    }

    /// Post a confirmed provider debit against the original capture. The owner
    /// shares its principal limit with linked refunds and writes one linked
    /// journal. Stable replay returns the original journal UUID.
    async fn post_linked_chargeback(
        &self,
        _context: PortContext,
        _request: LinkedChargebackRequest,
        _initiated_by: Option<Uuid>,
    ) -> Result<Uuid, PortError> {
        Err(PortError::unavailable(
            "accounting.linked_chargeback_unavailable",
            "The Accounting provider does not support linked chargebacks",
        ))
    }

    /// Clear a full, same-currency capture using explicit net and fees.
    /// The matching capture must already be posted by the same tenant and service.
    /// Use a stable key per capture. The owner writes one linked, balanced journal
    /// or none, even when several tenant rules are required.
    async fn post_linked_settlement(
        &self,
        _context: PortContext,
        _request: LinkedSettlementRequest,
        _initiated_by: Option<Uuid>,
    ) -> Result<Uuid, PortError> {
        Err(PortError::unavailable(
            "accounting.linked_settlement_unavailable",
            "The Accounting provider does not support linked settlements",
        ))
    }
}

/// A positive refund in minor units. The capture key is the idempotency key
/// originally used for `post_document` with operation `capture`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedRefundRequest {
    pub document_type: String,
    pub capture_document_id: Uuid,
    pub capture_posting_key: String,
    pub refund_document_id: Uuid,
    pub currency_code: String,
    pub amount_minor: i64,
}

/// Confirmed debited principal, excluding fees or recoveries, in minor units.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedChargebackRequest {
    pub document_type: String,
    pub capture_document_id: Uuid,
    pub capture_posting_key: String,
    pub chargeback_document_id: Uuid,
    pub currency_code: String,
    pub principal_minor: i64,
}

/// A full settlement of one capture. Net and fees are explicit non-negative
/// minor units; their sum must match the posted gross.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedSettlementRequest {
    pub document_type: String,
    pub capture_document_id: Uuid,
    pub capture_posting_key: String,
    pub currency_code: String,
    pub gross_minor: i64,
    pub net_minor: i64,
    pub provider_fee_minor: i64,
    pub marketplace_fee_minor: i64,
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

/// Stable key of the owner entity exposed to extension capabilities.
pub const ACCOUNTING_DOCUMENT_ENTITY_TYPE: &str = "accounting.document";
