//! Validate the selected provider's payout projection without importing storage.
use crate::{MAX_PAYOUT_ITEMS_PER_BATCH, MarketplacePayoutResponse};
use rustok_api::PortError;
use std::collections::HashSet;
use uuid::Uuid;

fn invalid() -> PortError {
    PortError::invariant_violation(
        "marketplace_payout.projection_unverified",
        "Selected payout projection identity or item amounts could not be verified",
    )
}

pub fn validate_payout_response(
    tenant_id: Uuid,
    payout: &MarketplacePayoutResponse,
) -> Result<(), PortError> {
    if tenant_id.is_nil()
        || payout.tenant_id != tenant_id
        || payout.id.is_nil()
        || payout.seller_id.is_nil()
        || payout.currency_code.len() != 3
        || !payout.currency_code.bytes().all(|b| b.is_ascii_uppercase())
        || payout.items.is_empty()
        || payout.items.len() > MAX_PAYOUT_ITEMS_PER_BATCH
    {
        return Err(invalid());
    }
    let mut item_ids = HashSet::new();
    let mut ledger_ids = HashSet::new();
    let mut total = 0_i64;
    for item in &payout.items {
        if item.tenant_id != tenant_id
            || item.payout_id != payout.id
            || item.id.is_nil()
            || item.ledger_entry_id.is_nil()
            || !item_ids.insert(item.id)
            || !ledger_ids.insert(item.ledger_entry_id)
            || item.amount <= 0
        {
            return Err(invalid());
        }
        total = total.checked_add(item.amount).ok_or_else(invalid)?;
    }
    if payout.total_amount != total {
        return Err(invalid());
    }
    Ok(())
}
