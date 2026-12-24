//! Verify a selected family provider even when its implementation is remote.
use crate::{
    ProcessMarketplaceFinancialReversalInput, ProcessMarketplaceFinancialReversalResponse,
};
use rustok_api::PortError;
use uuid::Uuid;

pub fn validate_financial_reversal_response(
    tenant_id: Uuid,
    request: &ProcessMarketplaceFinancialReversalInput,
    response: &ProcessMarketplaceFinancialReversalResponse,
) -> Result<(), PortError> {
    if response.order_id != request.reversal.order_id {
        return Err(PortError::invariant_violation(
            "marketplace_financial.invariant",
            "selected Marketplace reversal order does not match request",
        ));
    }
    rustok_marketplace_balance_ports::verify_ledger_reversal_response(
        tenant_id,
        &request.reversal,
        &response.reversal,
    )
}
