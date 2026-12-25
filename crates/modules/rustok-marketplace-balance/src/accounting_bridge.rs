/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! FBA Bridge connecting Marketplace Seller Escrow Ledger transactions to General Ledger journal entries.

use rustok_accounting_ports::{
    AccountingJournalRuntime, JournalPostingItem, JournalTransactionResponse,
    PostJournalTransactionInput, PostingDirection, normalize_journal_currency,
    verify_full_storno_request, verify_full_storno_response, verify_raw_journal_response,
};
use rustok_api::{PortContext, PortError};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::dto::{
    MarketplaceLedgerAccountCode, MarketplaceLedgerEntryDirection,
    MarketplaceLedgerReversalResponse, MarketplaceLedgerTransactionResponse,
};

/// Canonical Chart of Accounts mapping for Marketplace seller operations:
/// - `76.09`: Расчеты по средствам маркетплейса в эскроу (Marketplace Escrow / Clearing)
pub const ACCOUNT_MARKETPLACE_CLEARING: &str = "76.09";
/// - `90.01`: Выручка от комиссионных вознаграждений маркетплейса (Platform Commission Revenue)
pub const ACCOUNT_COMMISSION_REVENUE: &str = "90.01";
/// - `76.05`: Расчеты с продавцами маркетплейса (Seller Payable)
pub const ACCOUNT_SELLER_PAYABLE: &str = "76.05";

/// Bridge service translating Marketplace wallet transactions to General Ledger.
pub struct MarketplaceAccountingBridge {
    journal: AccountingJournalRuntime,
}

impl MarketplaceAccountingBridge {
    pub fn new(journal: AccountingJournalRuntime) -> Self {
        Self { journal }
    }

    /// Maps a completed marketplace transaction into balanced general ledger postings.
    pub fn map_to_journal_input(
        tx: &MarketplaceLedgerTransactionResponse,
        currency_code: &str,
    ) -> PostJournalTransactionInput {
        let mut lines = Vec::new();

        for entry in tx.entries.iter().filter(|entry| entry.amount != 0) {
            let account_code = match entry.account_code {
                MarketplaceLedgerAccountCode::MarketplaceClearing => ACCOUNT_MARKETPLACE_CLEARING,
                MarketplaceLedgerAccountCode::PlatformCommissionRevenue => {
                    ACCOUNT_COMMISSION_REVENUE
                }
                MarketplaceLedgerAccountCode::SellerPayable => ACCOUNT_SELLER_PAYABLE,
            };

            let direction = match entry.direction {
                MarketplaceLedgerEntryDirection::Debit => PostingDirection::Debit,
                MarketplaceLedgerEntryDirection::Credit => PostingDirection::Credit,
            };

            let cur = entry.currency_code.trim().to_ascii_uppercase();
            let cur = if cur.is_empty() {
                currency_code.trim().to_ascii_uppercase()
            } else {
                cur
            };

            lines.push(JournalPostingItem {
                account_code: account_code.to_string(),
                direction,
                amount_minor: entry.amount,
                currency_code: cur,
                party_id: entry.seller_id,
                contract_id: None,
                item_id: Some(entry.order_line_item_id),
                warehouse_id: None,
                description: Some(format!(
                    "Assessment {} allocation {}",
                    entry.assessment_id, entry.allocation_id
                )),
            });
        }

        PostJournalTransactionInput {
            transaction_number: Some(format!("MP-{}", tx.id)),
            document_type: tx.source_kind.clone(),
            document_id: Some(tx.order_id),
            description: Some(format!("Marketplace ledger sync for tx {}", tx.id)),
            posted_at: Some(tx.posted_at.into()),
            lines,
        }
    }

    /// Validates and posts the marketplace transaction to the central General Ledger.
    pub async fn post_to_general_ledger(
        &self,
        context: PortContext,
        tx: &MarketplaceLedgerTransactionResponse,
        currency_code: &str,
    ) -> Result<JournalTransactionResponse, PortError> {
        let tenant = write_tenant(&context)?;
        validate_source(tenant, tx, currency_code)?;
        let input = Self::map_to_journal_input(tx, currency_code);
        input.validate().map_err(|_| invalid_bridge())?;
        let response = self
            .journal
            .command_port()
            .post_transaction(context, input.clone())
            .await?;
        verify_raw_journal_response(tenant, &input, &response)?;
        Ok(response)
    }

    /// Generates storno reversal in the general ledger for a reversed marketplace transaction.
    pub async fn post_storno_reversal(
        &self,
        context: PortContext,
        original_gl_transaction_id: Uuid,
        reversal: &MarketplaceLedgerReversalResponse,
    ) -> Result<JournalTransactionResponse, PortError> {
        if original_gl_transaction_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_accounting_bridge.original_gl_transaction_id_invalid",
                "original_gl_transaction_id must not be nil UUID",
            ));
        }
        let tenant = write_tenant(&context)?;
        let tx = &reversal.transaction;
        validate_source(tenant, tx, &reversal.currency_code)?;
        let tx_entries: HashMap<_, _> = tx.entries.iter().map(|entry| (entry.id, entry)).collect();
        let mut linked = HashSet::new();
        let mut originals = HashSet::new();
        if reversal.id.is_nil()
            || reversal.tenant_id != tenant
            || reversal.transaction_id != tx.id
            || reversal.order_id != tx.order_id
            || reversal.source_id != tx.source_id
            || tx.source_kind != reversal.kind.source_kind()
            || reversal.reversed_transaction_id.is_nil()
            || reversal.reversed_transaction_id == tx.id
            || reversal.total_amount != tx.debit_total_amount
            || reversal.entries.len() != tx.entries.len()
            || reversal.entries.iter().any(|link| {
                link.reversed_entry_id.is_nil()
                    || tx_entries.contains_key(&link.reversed_entry_id)
                    || !originals.insert(link.reversed_entry_id)
                    || !linked.insert(link.entry.id)
                    || tx_entries.get(&link.entry.id).copied() != Some(&link.entry)
            })
        {
            return Err(invalid_bridge());
        }
        let original = self
            .journal
            .read_port()
            .read_transaction(context.clone(), original_gl_transaction_id)
            .await?;
        if original.id != original_gl_transaction_id
            || original.transaction_number != format!("MP-{}", reversal.reversed_transaction_id)
            || original.document_type != "commission_assessment_batch"
            || original.document_id != Some(reversal.order_id)
        {
            return Err(invalid_bridge());
        }
        let mapped = Self::map_to_journal_input(tx, &reversal.currency_code);
        // A storno reverses all original GL lines, not the requested partial refund.
        // Never turn a partial correction into a full reversal by calling that port.
        verify_full_storno_request(tenant, &original, &mapped.lines)?;
        let reason = format!("Marketplace reversal {}: {:?}", reversal.id, reversal.kind);
        let response = self
            .journal
            .command_port()
            .post_storno_reversal(context, original_gl_transaction_id, Some(reason))
            .await?;
        verify_full_storno_response(tenant, &original, &response)?;
        Ok(response)
    }
}

fn invalid_bridge() -> PortError {
    PortError::invariant_violation(
        "marketplace_accounting_bridge.unverified_ledger",
        "Marketplace ledger facts could not be verified for Accounting",
    )
}

fn write_tenant(context: &PortContext) -> Result<Uuid, PortError> {
    context.require_policy(rustok_api::PortCallPolicy::write())?;
    Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "marketplace_accounting_bridge.tenant_invalid",
                "tenant_id must be a non-nil UUID",
            )
        })
}

fn validate_source(
    tenant: Uuid,
    tx: &MarketplaceLedgerTransactionResponse,
    input_currency: &str,
) -> Result<(), PortError> {
    use crate::dto::MarketplaceLedgerTransactionStatus;
    let currency = normalize_journal_currency(input_currency).map_err(|_| invalid_bridge())?;
    if tenant.is_nil()
        || tx.tenant_id != tenant
        || tx.id.is_nil()
        || tx.order_id.is_nil()
        || tx.source_id.is_nil()
        || tx.currency_code != currency
        || tx.status != MarketplaceLedgerTransactionStatus::Posted
        || tx.entries.is_empty()
    {
        return Err(invalid_bridge());
    }
    let mut ids = HashSet::new();
    let mut debit = 0_i64;
    let mut credit = 0_i64;
    for entry in &tx.entries {
        if entry.tenant_id != tenant
            || entry.transaction_id != tx.id
            || entry.order_id != tx.order_id
            || entry.id.is_nil()
            || !ids.insert(entry.id)
            || entry.assessment_id.is_nil()
            || entry.allocation_id.is_nil()
            || entry.order_line_item_id.is_nil()
            || entry.currency_code != currency
            || entry.amount < 0
        {
            return Err(invalid_bridge());
        }
        match (entry.account_code, entry.seller_id) {
            (MarketplaceLedgerAccountCode::SellerPayable, Some(seller)) if !seller.is_nil() => {}
            (
                MarketplaceLedgerAccountCode::MarketplaceClearing
                | MarketplaceLedgerAccountCode::PlatformCommissionRevenue,
                None,
            ) => {}
            _ => return Err(invalid_bridge()),
        }
        let sum = match entry.direction {
            MarketplaceLedgerEntryDirection::Debit => &mut debit,
            MarketplaceLedgerEntryDirection::Credit => &mut credit,
        };
        *sum = sum.checked_add(entry.amount).ok_or_else(invalid_bridge)?;
    }
    if debit == 0
        || debit != credit
        || debit != tx.debit_total_amount
        || credit != tx.credit_total_amount
    {
        return Err(invalid_bridge());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{
        MarketplaceLedgerAccountCode, MarketplaceLedgerEntryDirection,
        MarketplaceLedgerEntryResponse, MarketplaceLedgerTransactionStatus,
    };
    use chrono::{FixedOffset, TimeZone, Utc};
    use rustok_accounting_ports::validate_transaction_balance;

    #[test]
    fn test_map_order_commission_to_balanced_gl() {
        let tx_id = Uuid::new_v4();
        let order_id = Uuid::new_v4();
        let seller_id = Uuid::new_v4();
        let tz = FixedOffset::east_opt(0).unwrap();
        let now = tz.from_utc_datetime(&Utc::now().naive_utc());

        // Standard marketplace allocation:
        // Customer paid 1000 RUB:
        // - Debit Escrow (Clearing): 1000 RUB
        // - Credit Platform Commission: 150 RUB
        // - Credit Seller Payable: 850 RUB
        let tx = MarketplaceLedgerTransactionResponse {
            id: tx_id,
            tenant_id: Uuid::new_v4(),
            order_id,
            source_kind: "commission_assessment_batch".to_string(),
            source_id: Uuid::new_v4(),
            currency_code: "RUB".to_string(),
            debit_total_amount: 100_000,
            credit_total_amount: 100_000,
            status: MarketplaceLedgerTransactionStatus::Posted,
            posted_at: now,
            metadata: serde_json::json!({}),
            created_at: now,
            entries: vec![
                MarketplaceLedgerEntryResponse {
                    id: Uuid::new_v4(),
                    tenant_id: Uuid::new_v4(),
                    transaction_id: tx_id,
                    order_id,
                    assessment_id: Uuid::new_v4(),
                    allocation_id: Uuid::new_v4(),
                    order_line_item_id: Uuid::new_v4(),
                    seller_id: Some(seller_id),
                    account_code: MarketplaceLedgerAccountCode::MarketplaceClearing,
                    direction: MarketplaceLedgerEntryDirection::Debit,
                    currency_code: "RUB".to_string(),
                    amount: 100_000,
                    metadata: serde_json::json!({}),
                    created_at: now,
                },
                MarketplaceLedgerEntryResponse {
                    id: Uuid::new_v4(),
                    tenant_id: Uuid::new_v4(),
                    transaction_id: tx_id,
                    order_id,
                    assessment_id: Uuid::new_v4(),
                    allocation_id: Uuid::new_v4(),
                    order_line_item_id: Uuid::new_v4(),
                    seller_id: None,
                    account_code: MarketplaceLedgerAccountCode::PlatformCommissionRevenue,
                    direction: MarketplaceLedgerEntryDirection::Credit,
                    currency_code: "RUB".to_string(),
                    amount: 15_000,
                    metadata: serde_json::json!({}),
                    created_at: now,
                },
                MarketplaceLedgerEntryResponse {
                    id: Uuid::new_v4(),
                    tenant_id: Uuid::new_v4(),
                    transaction_id: tx_id,
                    order_id,
                    assessment_id: Uuid::new_v4(),
                    allocation_id: Uuid::new_v4(),
                    order_line_item_id: Uuid::new_v4(),
                    seller_id: Some(seller_id),
                    account_code: MarketplaceLedgerAccountCode::SellerPayable,
                    direction: MarketplaceLedgerEntryDirection::Credit,
                    currency_code: "RUB".to_string(),
                    amount: 85_000,
                    metadata: serde_json::json!({}),
                    created_at: now,
                },
            ],
        };

        let input = MarketplaceAccountingBridge::map_to_journal_input(&tx, "RUB");
        assert_eq!(input.document_type, "commission_assessment_batch");
        assert_eq!(input.document_id, Some(order_id));
        assert_eq!(input.lines.len(), 3);

        // Verify that the mapped input satisfies the general ledger balance invariant:
        let balance_check = input.lines.iter().map(|line| {
            (
                line.currency_code.as_str(),
                line.direction,
                line.amount_minor,
            )
        });
        assert!(validate_transaction_balance(balance_check).is_ok());
    }
}
