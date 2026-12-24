//! Exact, order-independent evidence for a committed commission ledger batch.
use crate::{
    MarketplaceLedgerAccountCode as Account, MarketplaceLedgerEntryDirection as Direction,
    MarketplaceLedgerTransactionResponse, MarketplaceLedgerTransactionStatus,
};
use rustok_api::PortError;
use rustok_marketplace_commission_ports::MarketplaceCommissionAssessmentResponse;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub const COMMISSION_BATCH_SOURCE_KIND: &str = "commission_assessment_batch";

fn invalid() -> PortError {
    PortError::invariant_violation(
        "marketplace_ledger.assessment_postings_unverified",
        "Selected ledger postings do not match the exact commission assessment batch",
    )
}

fn hash_rows(mut rows: Vec<String>) -> String {
    rows.sort_unstable();
    let mut hasher = Sha256::new();
    for row in rows {
        hasher.update((row.len() as u64).to_be_bytes());
        hasher.update(row.as_bytes());
    }
    hex::encode(hasher.finalize())
}

/// Same canonical row encoding already used by the pre-capture Commerce checkpoint.
/// Call only after validating the assessment batch's scope and economics.
pub fn commission_assessment_set_hash(rows: &[MarketplaceCommissionAssessmentResponse]) -> String {
    hash_rows(
        rows.iter()
            .map(|item| {
                format!(
                    "{}|{}|{}|{}|{}|{}|{}|{}|{}",
                    item.id,
                    item.allocation_id,
                    item.order_line_item_id,
                    item.seller_id,
                    item.listing_id,
                    item.rule_id,
                    item.rule_version,
                    item.commission_amount,
                    item.seller_proceeds_amount
                )
            })
            .collect(),
    )
}

#[derive(Debug, PartialEq, Eq)]
pub struct LedgerAssessmentEvidence {
    pub assessment_set_hash: String,
    pub assessment_count: usize,
    pub commission_total_amount: i64,
    pub seller_proceeds_total_amount: i64,
}

/// Require precisely one clearing debit, one commission credit and one seller-payable
/// credit per assessment; no substituted scope, identities or extra postings.
/// Zero amounts are intentionally allowed, as they are in the immutable owner ledger.
pub fn verify_ledger_assessment_postings(
    tenant_id: Uuid,
    order_id: Uuid,
    tx: &MarketplaceLedgerTransactionResponse,
    expected_hash: &str,
) -> Result<LedgerAssessmentEvidence, PortError> {
    if tenant_id.is_nil()
        || order_id.is_nil()
        || tx.id.is_nil()
        || tx.tenant_id != tenant_id
        || tx.order_id != order_id
        || tx.source_id != order_id
        || tx.source_kind != COMMISSION_BATCH_SOURCE_KIND
        || tx.status != MarketplaceLedgerTransactionStatus::Posted
        || tx.currency_code.len() != 3
        || !tx.currency_code.bytes().all(|b| b.is_ascii_uppercase())
        || tx.entries.is_empty()
    {
        return Err(invalid());
    }
    let mut ids = HashSet::new();
    let mut groups: HashMap<Uuid, Vec<_>> = HashMap::new();
    for entry in &tx.entries {
        if entry.id.is_nil()
            || !ids.insert(entry.id)
            || entry.tenant_id != tenant_id
            || entry.transaction_id != tx.id
            || entry.order_id != order_id
            || entry.assessment_id.is_nil()
            || entry.allocation_id.is_nil()
            || entry.order_line_item_id.is_nil()
            || entry.currency_code != tx.currency_code
            || entry.amount < 0
        {
            return Err(invalid());
        }
        groups.entry(entry.assessment_id).or_default().push(entry);
    }
    let mut allocations = HashSet::new();
    let mut lines = HashSet::new();
    let mut rows = Vec::with_capacity(groups.len());
    let mut debit: i64 = 0;
    let mut commission: i64 = 0;
    let mut proceeds: i64 = 0;
    for (assessment, entries) in groups {
        if entries.len() != 3 {
            return Err(invalid());
        }
        let first = entries[0];
        if !allocations.insert(first.allocation_id) || !lines.insert(first.order_line_item_id) {
            return Err(invalid());
        }
        let listing = metadata_uuid(&first.metadata, "listing_id")?;
        let rule = metadata_uuid(&first.metadata, "rule_id")?;
        let version = first
            .metadata
            .get("rule_version")
            .and_then(|value| value.as_i64())
            .filter(|n| *n > 0)
            .ok_or_else(invalid)?;
        let mut clearing_amount = None;
        let mut commission_amount = None;
        let mut payable = None;
        for entry in entries {
            if entry.allocation_id != first.allocation_id
                || entry.order_line_item_id != first.order_line_item_id
                || metadata_uuid(&entry.metadata, "listing_id")? != listing
                || metadata_uuid(&entry.metadata, "rule_id")? != rule
                || entry.metadata.get("rule_version").and_then(|v| v.as_i64()) != Some(version)
            {
                return Err(invalid());
            }
            match (entry.account_code, entry.direction, entry.seller_id) {
                (Account::MarketplaceClearing, Direction::Debit, None)
                    if clearing_amount.is_none() =>
                {
                    clearing_amount = Some(entry.amount)
                }
                (Account::PlatformCommissionRevenue, Direction::Credit, None)
                    if commission_amount.is_none() =>
                {
                    commission_amount = Some(entry.amount)
                }
                (Account::SellerPayable, Direction::Credit, Some(seller))
                    if !seller.is_nil() && payable.is_none() =>
                {
                    payable = Some((seller, entry.amount))
                }
                _ => return Err(invalid()),
            }
        }
        let clearing = clearing_amount.ok_or_else(invalid)?;
        let fee = commission_amount.ok_or_else(invalid)?;
        let (seller, seller_amount) = payable.ok_or_else(invalid)?;
        if fee.checked_add(seller_amount) != Some(clearing) {
            return Err(invalid());
        }
        debit = debit.checked_add(clearing).ok_or_else(invalid)?;
        commission = commission.checked_add(fee).ok_or_else(invalid)?;
        proceeds = proceeds.checked_add(seller_amount).ok_or_else(invalid)?;
        rows.push(format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}",
            assessment,
            first.allocation_id,
            first.order_line_item_id,
            seller,
            listing,
            rule,
            version,
            fee,
            seller_amount
        ));
    }
    let count = rows.len();
    let hash = hash_rows(rows);
    if tx.debit_total_amount != debit || tx.credit_total_amount != debit || hash != expected_hash {
        return Err(invalid());
    }
    Ok(LedgerAssessmentEvidence {
        assessment_set_hash: hash,
        assessment_count: count,
        commission_total_amount: commission,
        seller_proceeds_total_amount: proceeds,
    })
}

fn metadata_uuid(metadata: &serde_json::Value, key: &str) -> Result<Uuid, PortError> {
    metadata
        .get(key)
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|id| !id.is_nil())
        .ok_or_else(invalid)
}
