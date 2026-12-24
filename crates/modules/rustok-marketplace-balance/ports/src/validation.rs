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

/// The normalized reversal contract is checked before calling any selected owner.
pub fn validate_reversal_request(
    input: &crate::PostMarketplaceLedgerReversalInput,
) -> Result<i64, PortError> {
    let invalid = || {
        PortError::validation(
            "marketplace_ledger.reversal_input_invalid",
            "invalid normalized financial reversal",
        )
    };
    let currency = input.currency_code.trim().to_ascii_uppercase();
    if input.order_id.is_nil()
        || input.source_id.is_nil()
        || currency.len() != 3
        || !currency.bytes().all(|b| b.is_ascii_uppercase())
        || input.lines.is_empty()
        || input.lines.len() > crate::MAX_LEDGER_REVERSAL_LINES
        || !input.metadata.is_object()
    {
        return Err(invalid());
    }
    let mut assessments = HashSet::new();
    let mut allocations = HashSet::new();
    let mut lines = HashSet::new();
    let mut total = 0_i64;
    for line in &input.lines {
        if [
            line.assessment_id,
            line.allocation_id,
            line.order_line_item_id,
            line.seller_id,
        ]
        .iter()
        .any(Uuid::is_nil)
        {
            return Err(PortError::validation(
                "marketplace_ledger.reversal_input_invalid",
                "reversal line ids must not be nil",
            ));
        }
        if !assessments.insert(line.assessment_id)
            || !allocations.insert(line.allocation_id)
            || !lines.insert(line.order_line_item_id)
            || line.commission_amount < 0
            || line.seller_amount < 0
        {
            return Err(invalid());
        }
        let amount = line
            .commission_amount
            .checked_add(line.seller_amount)
            .filter(|n| *n > 0)
            .ok_or_else(invalid)?;
        total = total.checked_add(amount).ok_or_else(invalid)?;
    }
    Ok(total)
}

/// Verify the complete selected reversal: the linked postings must be exactly the
/// transaction postings and exactly reverse the normalized request's facts.
/// The owner alone verifies each reversed_entry_id against its persisted lineage.
pub fn verify_ledger_reversal_response(
    tenant_id: Uuid,
    input: &crate::PostMarketplaceLedgerReversalInput,
    response: &crate::MarketplaceLedgerReversalResponse,
) -> Result<(), PortError> {
    let invalid = || {
        PortError::invariant_violation(
            "marketplace_ledger.reversal_postings_unverified",
            "selected reversal postings do not match normalized request",
        )
    };
    let total = validate_reversal_request(input)?;
    let currency = input.currency_code.trim().to_ascii_uppercase();
    let tx = &response.transaction;
    if tenant_id.is_nil()
        || response.tenant_id != tenant_id
        || tx.tenant_id != tenant_id
        || response.id.is_nil()
        || tx.id.is_nil()
        || response.transaction_id != tx.id
        || response.reversed_transaction_id.is_nil()
        || response.reversed_transaction_id == tx.id
        || response.kind != input.kind
        || response.source_id != input.source_id
        || response.order_id != input.order_id
        || tx.source_kind != input.kind.source_kind()
        || tx.source_id != input.source_id
        || tx.order_id != input.order_id
        || response.currency_code != currency
        || tx.currency_code != currency
        || tx.status != MarketplaceLedgerTransactionStatus::Posted
        || response.total_amount != total
        || tx.debit_total_amount != total
        || tx.credit_total_amount != total
        || response.reversed_at.timestamp_micros() != input.reversed_at.timestamp_micros()
        || tx.posted_at.timestamp_micros() != input.reversed_at.timestamp_micros()
    {
        return Err(invalid());
    }
    let expected: HashMap<_, _> = input
        .lines
        .iter()
        .map(|line| (line.assessment_id, line))
        .collect();
    let count = input
        .lines
        .iter()
        .map(|line| {
            1 + usize::from(line.commission_amount > 0) + usize::from(line.seller_amount > 0)
        })
        .sum::<usize>();
    if response.entries.len() != count || tx.entries.len() != count {
        return Err(invalid());
    }
    let tx_entries: HashMap<_, _> = tx.entries.iter().map(|entry| (entry.id, entry)).collect();
    if tx_entries.len() != count {
        return Err(invalid());
    }
    let mut entries = HashSet::new();
    let mut originals = HashSet::new();
    let mut accounts = HashSet::new();
    for link in &response.entries {
        let entry = &link.entry;
        let line = expected.get(&entry.assessment_id).ok_or_else(invalid)?;
        if entry.id.is_nil()
            || link.reversed_entry_id.is_nil()
            || !entries.insert(entry.id)
            || !originals.insert(link.reversed_entry_id)
            || tx_entries.contains_key(&link.reversed_entry_id)
            || tx_entries.get(&entry.id).copied() != Some(entry)
            || entry.tenant_id != tenant_id
            || entry.transaction_id != tx.id
            || entry.order_id != input.order_id
            || entry.allocation_id != line.allocation_id
            || entry.order_line_item_id != line.order_line_item_id
            || entry.currency_code != currency
            || entry.amount <= 0
            || !accounts.insert((entry.assessment_id, entry.account_code.as_str()))
        {
            return Err(invalid());
        }
        let (direction, amount, seller, bucket) = match entry.account_code {
            Account::MarketplaceClearing => (
                Direction::Credit,
                line.commission_amount
                    .checked_add(line.seller_amount)
                    .ok_or_else(invalid)?,
                None,
                None,
            ),
            Account::PlatformCommissionRevenue => {
                (Direction::Debit, line.commission_amount, None, None)
            }
            Account::SellerPayable => (
                Direction::Debit,
                line.seller_amount,
                Some(line.seller_id),
                Some(line.seller_balance_bucket),
            ),
        };
        if entry.direction != direction
            || entry.amount != amount
            || entry.seller_id != seller
            || link.seller_balance_bucket != bucket
        {
            return Err(invalid());
        }
    }
    Ok(())
}
