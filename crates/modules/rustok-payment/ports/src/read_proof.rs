//! Shared owner/consumer proof for selected Payment projections.
use std::collections::BTreeSet;

use crate::*;
use rustok_api::PortError;
use uuid::Uuid;

fn verify(ok: bool) -> Result<(), PortError> {
    if ok {
        Ok(())
    } else {
        Err(PortError::invariant_violation(
            "payment.projection_unverified",
            "Payment projection does not match the requested scope",
        ))
    }
}

fn refund_row(tenant: Uuid, row: &RefundResponse) -> bool {
    !tenant.is_nil()
        && row.tenant_id == tenant
        && !row.id.is_nil()
        && !row.payment_collection_id.is_nil()
        && row.status_kind() != RefundStatusKind::Unknown
}

fn distinct_non_nil(ids: impl Iterator<Item = Uuid>) -> bool {
    let mut known = BTreeSet::new();
    ids.into_iter().all(|id| !id.is_nil() && known.insert(id))
}

fn collection_row(tenant: Uuid, row: &PaymentCollectionResponse) -> bool {
    !tenant.is_nil()
        && row.tenant_id == tenant
        && !row.id.is_nil()
        && row.status_kind() != PaymentCollectionStatusKind::Unknown
        && row.cart_id.is_none_or(|id| !id.is_nil())
        && row.order_id.is_none_or(|id| !id.is_nil())
        && row.customer_id.is_none_or(|id| !id.is_nil())
        && distinct_non_nil(row.payments.iter().map(|payment| payment.id))
        && distinct_non_nil(row.refunds.iter().map(|refund| refund.id))
        && row.payments.iter().all(|payment| {
            payment.payment_collection_id == row.id
                && payment.status_kind() != PaymentStatusKind::Unknown
        })
        && row
            .refunds
            .iter()
            .all(|refund| refund.payment_collection_id == row.id && refund_row(tenant, refund))
}

fn status_matches(filter: Option<&str>, actual: &str) -> bool {
    filter
        .map(str::trim)
        .filter(|status| !status.is_empty())
        .is_none_or(|status| actual.eq_ignore_ascii_case(status))
}

fn page_ids(page: u64, per_page: u64, total: u64, ids: impl Iterator<Item = Uuid>) -> bool {
    if page == 0 || per_page == 0 {
        return false;
    }
    let mut known = BTreeSet::new();
    for id in ids {
        if id.is_nil() || !known.insert(id) || known.len() as u64 > per_page {
            return false;
        }
    }
    let count = known.len() as u64;
    count == 0
        || page
            .saturating_sub(1)
            .saturating_mul(per_page)
            .saturating_add(count)
            <= total
}

pub fn validate_payment_collection_projection_response(
    tenant: Uuid,
    request: &ReadPaymentCollectionProjectionRequest,
    row: &PaymentCollectionResponse,
) -> Result<(), PortError> {
    verify(row.id == request.collection_id && collection_row(tenant, row))
}

pub fn validate_payment_collection_projection_page(
    tenant: Uuid,
    request: &ListPaymentCollectionProjectionsRequest,
    response: &PaymentCollectionProjectionPage,
) -> Result<(), PortError> {
    verify(
        !tenant.is_nil()
            && page_ids(
                request.page,
                request.per_page,
                response.total,
                response.items.iter().map(|row| row.id),
            )
            && response.items.iter().all(|row| {
                collection_row(tenant, row)
                    && request.order_id.is_none_or(|id| row.order_id == Some(id))
                    && request.cart_id.is_none_or(|id| row.cart_id == Some(id))
                    && request
                        .customer_id
                        .is_none_or(|id| row.customer_id == Some(id))
                    && status_matches(request.status.as_deref(), &row.status)
            }),
    )
}

pub fn validate_reusable_payment_collection_response(
    tenant: Uuid,
    request: &ReusablePaymentCollectionByCartRequest,
    row: &Option<PaymentCollectionResponse>,
) -> Result<(), PortError> {
    verify(
        !tenant.is_nil()
            && !request.cart_id.is_nil()
            && row.as_ref().is_none_or(|row| {
                collection_row(tenant, row)
                    && row.cart_id == Some(request.cart_id)
                    && matches!(
                        row.status_kind(),
                        PaymentCollectionStatusKind::Pending
                            | PaymentCollectionStatusKind::Authorized
                            | PaymentCollectionStatusKind::Captured
                    )
            }),
    )
}

pub fn validate_latest_payment_collection_response(
    tenant: Uuid,
    request: &LatestPaymentCollectionByOrderRequest,
    row: &Option<PaymentCollectionResponse>,
) -> Result<(), PortError> {
    verify(
        !tenant.is_nil()
            && !request.order_id.is_nil()
            && row.as_ref().is_none_or(|row| {
                collection_row(tenant, row) && row.order_id == Some(request.order_id)
            }),
    )
}

pub fn validate_refund_projection_response(
    tenant: Uuid,
    request: &ReadRefundProjectionRequest,
    row: &RefundResponse,
) -> Result<(), PortError> {
    verify(row.id == request.refund_id && refund_row(tenant, row))
}

pub fn validate_refund_projection_page(
    tenant: Uuid,
    request: &ListRefundProjectionsRequest,
    response: &RefundProjectionPage,
) -> Result<(), PortError> {
    verify(
        !tenant.is_nil()
            && response.tenant_id == tenant
            && response.order_id == request.order_id
            && page_ids(
                request.page,
                request.per_page,
                response.total,
                response.items.iter().map(|row| row.id),
            )
            && response.items.iter().all(|row| {
                refund_row(tenant, row)
                    && request
                        .payment_collection_id
                        .is_none_or(|id| row.payment_collection_id == id)
                    && status_matches(request.status.as_deref(), &row.status)
            }),
    )
}

pub fn validate_payment_order_refund_page(
    tenant: Uuid,
    request: &ListRefundsByOrderRequest,
    response: &PaymentOrderRefundPage,
) -> Result<(), PortError> {
    verify(
        !tenant.is_nil()
            && !request.order_id.is_nil()
            && response.tenant_id == tenant
            && response.order_id == request.order_id
            && page_ids(
                request.page,
                request.per_page,
                response.total,
                response.items.iter().map(|row| row.id),
            )
            && response.items.iter().all(|row| {
                refund_row(tenant, row) && status_matches(request.status.as_deref(), &row.status)
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn order_refund_page_requires_exact_scope_even_when_empty() {
        let tenant = Uuid::new_v4();
        let order = Uuid::new_v4();
        let request = ListRefundsByOrderRequest {
            order_id: order,
            page: 1,
            per_page: 20,
            status: None,
        };
        let mut response = PaymentOrderRefundPage {
            tenant_id: tenant,
            order_id: order,
            items: vec![],
            total: 0,
        };
        assert!(validate_payment_order_refund_page(tenant, &request, &response).is_ok());
        response.order_id = Uuid::new_v4();
        assert!(validate_payment_order_refund_page(tenant, &request, &response).is_err());
        response.order_id = order;
        response.tenant_id = Uuid::new_v4();
        assert!(validate_payment_order_refund_page(tenant, &request, &response).is_err());
    }
}

/// A command may replay a later valid lifecycle state, but its identity may never change.
pub fn validate_admin_collection_command_response(
    tenant: Uuid,
    collection_id: Uuid,
    row: &PaymentCollectionResponse,
) -> Result<(), PortError> {
    validate_payment_collection_projection_response(
        tenant,
        &ReadPaymentCollectionProjectionRequest { collection_id },
        row,
    )
}

pub fn validate_admin_refund_creation_response(
    tenant: Uuid,
    collection_id: Uuid,
    amount: rust_decimal::Decimal,
    row: &RefundResponse,
) -> Result<(), PortError> {
    verify(
        refund_row(tenant, row)
            && row.payment_collection_id == collection_id
            && row.amount == amount,
    )
}

pub fn validate_admin_refund_transition_response(
    tenant: Uuid,
    refund_id: Uuid,
    row: &RefundResponse,
) -> Result<(), PortError> {
    validate_refund_projection_response(tenant, &ReadRefundProjectionRequest { refund_id }, row)
}
