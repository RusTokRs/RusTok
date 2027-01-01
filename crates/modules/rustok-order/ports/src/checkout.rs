//! Owner-defined checkout identity, completion, settlement and compensation contracts.

use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    CreateOrderInput, OrderResponse, OrderStatusKind, OrderStatusRequest, OrderStatusSnapshot,
};

/// Transport-neutral order-owner boundary for durable checkout identity.
#[async_trait]
pub trait CheckoutOrderIdentityPort: Send + Sync {
    async fn read_by_operation(
        &self,
        context: PortContext,
        request: ReadCheckoutOrderIdentityByOperationRequest,
    ) -> Result<Option<CheckoutOrderIdentitySnapshot>, PortError>;

    async fn read_by_cart(
        &self,
        context: PortContext,
        request: ReadCheckoutOrderIdentityByCartRequest,
    ) -> Result<Option<CheckoutOrderIdentitySnapshot>, PortError>;

    async fn bind(
        &self,
        context: PortContext,
        request: BindCheckoutOrderIdentityRequest,
    ) -> Result<CheckoutOrderIdentitySnapshot, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadCheckoutOrderIdentityByOperationRequest {
    pub checkout_operation_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadCheckoutOrderIdentityByCartRequest {
    pub cart_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BindCheckoutOrderIdentityRequest {
    pub checkout_operation_id: Uuid,
    pub order_id: Uuid,
    pub cart_id: Uuid,
    pub payment_collection_id: Option<Uuid>,
    pub shipping_option_id: Option<Uuid>,
    pub snapshot_hash: String,
    pub request_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutOrderIdentitySnapshot {
    pub checkout_operation_id: Uuid,
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub source_cart_id: Option<Uuid>,
    pub payment_collection_id: Option<Uuid>,
    pub shipping_option_id: Option<Uuid>,
    pub snapshot_hash: Option<String>,
    pub request_hash: Option<String>,
}

/// Transport-neutral owner boundary for checkout completion and recovery reads.
#[async_trait]
pub trait CheckoutCompletionPort: Send + Sync {
    async fn complete_checkout(
        &self,
        context: PortContext,
        request: CompleteCheckoutPortRequest,
    ) -> Result<CheckoutCompletionSnapshot, PortError>;

    async fn read_checkout_result(
        &self,
        context: PortContext,
        request: CheckoutResultRequest,
    ) -> Result<CheckoutCompletionSnapshot, PortError>;

    async fn read_checkout_result_by_operation(
        &self,
        context: PortContext,
        request: CheckoutResultByOperationRequest,
    ) -> Result<CheckoutCompletionSnapshot, PortError>;

    async fn read_order_status(
        &self,
        context: PortContext,
        request: OrderStatusRequest,
    ) -> Result<OrderStatusSnapshot, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompleteCheckoutPortRequest {
    pub cart_id: Uuid,
    pub customer_id: Option<Uuid>,
    pub payment_collection_id: Option<Uuid>,
    pub shipping_option_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub locale: Option<String>,
    pub fallback_locale: Option<String>,
    pub currency_code: String,
    pub shipping_total: Decimal,
    pub line_items: Vec<crate::CreateOrderLineItemInput>,
    pub adjustments: Vec<crate::CreateOrderAdjustmentInput>,
    pub tax_lines: Vec<crate::CreateOrderTaxLineInput>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckoutResultRequest {
    pub cart_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckoutResultByOperationRequest {
    pub checkout_operation_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckoutCompletionSnapshot {
    pub order_id: Uuid,
    pub status: String,
    pub currency_code: String,
    pub total: Decimal,
    pub payment_collection_id: Option<Uuid>,
}

impl CheckoutCompletionSnapshot {
    pub fn from_response(response: &OrderResponse, payment_collection_id: Option<Uuid>) -> Self {
        Self {
            order_id: response.id,
            status: response.status.clone(),
            currency_code: response.currency_code.clone(),
            total: response.total_amount,
            payment_collection_id,
        }
    }
}

#[async_trait]
pub trait CheckoutOrderCompensationPort: Send + Sync {
    async fn compensate_checkout_order(
        &self,
        context: PortContext,
        request: CheckoutOrderCompensationRequest,
    ) -> Result<Option<CheckoutOrderCompensationSnapshot>, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckoutOrderCompensationRequest {
    pub checkout_operation_id: Uuid,
    pub cart_id: Uuid,
    pub expected_order_id: Option<Uuid>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckoutOrderCompensationSnapshot {
    pub order_id: Uuid,
    pub status: String,
}

impl CheckoutOrderCompensationSnapshot {
    pub fn status_kind(&self) -> OrderStatusKind {
        OrderStatusKind::from_raw(self.status.as_str())
    }
}

#[async_trait]
pub trait CheckoutOrderPaymentSettlementPort: Send + Sync {
    async fn settle_checkout_payment(
        &self,
        context: PortContext,
        request: SettleCheckoutOrderPaymentRequest,
    ) -> Result<OrderResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettleCheckoutOrderPaymentRequest {
    pub checkout_operation_id: Uuid,
    pub cart_id: Uuid,
    pub order_id: Uuid,
    pub payment_collection_id: Uuid,
    pub payment_reference: String,
    pub payment_method: String,
    pub locale: Option<String>,
    pub fallback_locale: Option<String>,
}

/// Stage-specific writes. Pending creation and confirmation remain distinct
/// so Commerce may adopt Inventory between the two owner transactions.
#[async_trait]
pub trait CheckoutOrderLifecyclePort: Send + Sync {
    async fn create_pending_checkout_order(
        &self,
        context: PortContext,
        request: CreatePendingCheckoutOrderRequest,
    ) -> Result<CreatedCheckoutOrder, PortError>;

    async fn confirm_checkout_order(
        &self,
        context: PortContext,
        request: ConfirmCheckoutOrderRequest,
    ) -> Result<OrderResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatePendingCheckoutOrderRequest {
    pub checkout_operation_id: Uuid,
    pub cart_id: Uuid,
    pub snapshot_hash: String,
    pub request_hash: String,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub input: CreateOrderInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatedCheckoutOrder {
    pub order: OrderResponse,
    pub identity: CheckoutOrderIdentitySnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfirmCheckoutOrderRequest {
    pub projection: ReadCheckoutOrderProjectionRequest,
}

/// Verify the selected projection's economics against the frozen request.
/// This is a response proof, not an alternate Order pricing executor.
pub fn validate_checkout_order_economics_response(
    input: &CreateOrderInput,
    order: &OrderResponse,
) -> Result<(), PortError> {
    let invalid = || {
        PortError::invariant_violation(
            "order.checkout_creation_economics_invalid",
            "checkout Order economics do not match the frozen request",
        )
    };
    let subtotal = input
        .line_items
        .iter()
        .try_fold(Decimal::ZERO, |sum, item| {
            sum.checked_add(item.unit_price.checked_mul(Decimal::from(item.quantity))?)
        })
        .ok_or_else(invalid)?;
    let adjustments = input
        .adjustments
        .iter()
        .try_fold(Decimal::ZERO, |sum, value| sum.checked_add(value.amount))
        .ok_or_else(invalid)?;
    let tax = input
        .tax_lines
        .iter()
        .try_fold(Decimal::ZERO, |sum, value| sum.checked_add(value.amount))
        .ok_or_else(invalid)?;
    let tax_included = input.tax_lines.iter().any(|line| {
        line.metadata
            .get("tax_included")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    });
    let base = subtotal
        .checked_sub(adjustments)
        .and_then(|value| value.checked_add(input.shipping_total))
        .ok_or_else(invalid)?;
    let total = if tax_included {
        base
    } else {
        base.checked_add(tax).ok_or_else(invalid)?
    };
    if order.subtotal_amount != subtotal
        || order.adjustment_total != adjustments
        || order.shipping_total != input.shipping_total
        || order.tax_total != tax
        || order.tax_included != tax_included
        || order.total_amount != total
        || order.line_items.len() != input.line_items.len()
    {
        return Err(invalid());
    }
    Ok(())
}

/// Resolve the immutable prepared language before any Order write. The Cart
/// context is the admitted snapshot, not a current publication preference.
pub fn checkout_order_snapshot_locale(
    metadata: &Value,
    channel_id: Option<Uuid>,
) -> Result<rustok_api::RuntimeLocale, PortError> {
    let value = metadata
        .get("cart_context")
        .and_then(Value::as_object)
        .and_then(|context| context.get("locale"))
        .or_else(|| metadata.get("locale"))
        .or_else(|| metadata.get("locale_code"))
        .or_else(|| {
            metadata
                .get("context")
                .and_then(|context| context.get("locale"))
        })
        .or_else(|| {
            metadata
                .get("store_context")
                .and_then(|context| context.get("locale"))
        });
    let tag = match value {
        Some(value) => value.as_str().ok_or_else(|| {
            PortError::validation(
                "checkout.order_locale_invalid",
                "Prepared checkout language must be a string",
            )
        })?,
        None if channel_id.is_some() => {
            return Err(PortError::validation(
                "checkout.order_locale_required",
                "Prepared checkout must carry its saved language",
            ));
        }
        None => rustok_api::PLATFORM_FALLBACK_LOCALE,
    };
    rustok_api::RuntimeLocale::new(tag)
        .map_err(|error| PortError::validation("checkout.order_locale_invalid", error.to_string()))
}

pub fn validate_checkout_order_creation_response(
    tenant_id: Uuid,
    request: &CreatePendingCheckoutOrderRequest,
    response: &CreatedCheckoutOrder,
) -> Result<(), PortError> {
    let identity = &response.identity;
    let order = &response.order;
    if tenant_id.is_nil()
        || order.id.is_nil()
        || identity.tenant_id != tenant_id
        || order.tenant_id != tenant_id
        || identity.order_id != order.id
        || identity.checkout_operation_id != request.checkout_operation_id
        || identity.source_cart_id != Some(request.cart_id)
        || identity.snapshot_hash.as_deref() != Some(request.snapshot_hash.as_str())
        || identity.request_hash.as_deref() != Some(request.request_hash.as_str())
        || identity.payment_collection_id.is_some()
        || identity.shipping_option_id.is_some()
        || order.status_kind() != OrderStatusKind::Pending
        || order.channel_id != request.channel_id
        || order.channel_slug.as_deref() != request.channel_slug.as_deref()
        || order.customer_id != request.input.customer_id
        || !order
            .currency_code
            .eq_ignore_ascii_case(request.input.currency_code.trim())
    {
        return Err(PortError::invariant_violation(
            "order.checkout_creation_response_invalid",
            "checkout Order creation response does not match the requested identity",
        ));
    }
    let expected_locale =
        checkout_order_snapshot_locale(&request.input.metadata, request.channel_id)?;
    // The same immutable effective locale is retained in the owner snapshot.
    // Historical detached requests without an explicit language do not prove
    // a particular locale; still validate any scoped or explicit evidence.
    if request.channel_id.is_some()
        || request.input.metadata.get("cart_context").is_some()
        || request.input.metadata.get("locale").is_some()
        || request.input.metadata.get("locale_code").is_some()
    {
        let saved_locale = checkout_order_snapshot_locale(&order.metadata, order.channel_id)
            .map_err(|_| {
                PortError::invariant_violation(
                    "order.checkout_creation_locale_invalid",
                    "Order language evidence is missing or invalid",
                )
            })?;
        let materialized = order.metadata.get("locale").map(|value| {
            value
                .as_str()
                .and_then(|tag| rustok_api::RuntimeLocale::new(tag).ok())
        });
        if saved_locale != expected_locale
            || materialized.is_some_and(|value| value.as_ref() != Some(&expected_locale))
        {
            return Err(PortError::invariant_violation(
                "order.checkout_creation_locale_invalid",
                "Order language evidence differs from the prepared checkout",
            ));
        }
    }
    validate_checkout_order_economics_response(&request.input, order)
}

pub fn validate_checkout_order_confirmation_response(
    tenant_id: Uuid,
    request: &ConfirmCheckoutOrderRequest,
    response: &OrderResponse,
) -> Result<(), PortError> {
    validate_checkout_order_projection_response(tenant_id, &request.projection, response)?;
    if response.status_kind() != OrderStatusKind::Confirmed {
        return Err(PortError::invariant_violation(
            "order.checkout_confirmation_response_invalid",
            "checkout Order confirmation response is not confirmed",
        ));
    }
    Ok(())
}

/// Preserve the existing frozen staged-cart digest, excluding only the
/// derived hash field itself from the canonical request (never hash a hash).
pub fn checkout_order_request_hash(
    input: &CreateOrderInput,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
) -> Result<String, PortError> {
    use sha2::{Digest, Sha256};
    let mut input = input.clone();
    if let Some(checkout) = input
        .metadata
        .get_mut("checkout")
        .and_then(serde_json::Value::as_object_mut)
    {
        checkout.remove("order_request_hash");
    }
    let value = serde_json::to_value((&input, channel_id, channel_slug)).map_err(|_| {
        PortError::validation(
            "checkout.order_request_invalid",
            "checkout order creation request could not be serialized",
        )
    })?;
    fn canonicalize(value: serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(values) => {
                let ordered = values
                    .into_iter()
                    .map(|(key, value)| (key, canonicalize(value)))
                    .collect::<std::collections::BTreeMap<_, _>>();
                serde_json::Value::Object(ordered.into_iter().collect())
            }
            serde_json::Value::Array(values) => {
                serde_json::Value::Array(values.into_iter().map(canonicalize).collect())
            }
            value => value,
        }
    }
    let payload = serde_json::to_vec(&canonicalize(value)).map_err(|_| {
        PortError::validation(
            "checkout.order_request_invalid",
            "checkout order creation request could not be encoded",
        )
    })?;
    Ok(Sha256::digest(payload)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Reads the Order bound to one already admitted durable checkout operation.
/// This capability has no creation or lifecycle-write operation.
#[async_trait]
pub trait CheckoutOrderProjectionReadPort: Send + Sync {
    async fn read_checkout_order(
        &self,
        context: PortContext,
        request: ReadCheckoutOrderProjectionRequest,
    ) -> Result<OrderResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadCheckoutOrderProjectionRequest {
    pub checkout_operation_id: Uuid,
    pub expected_order_id: Uuid,
    pub expected_cart_id: Uuid,
    pub locale: Option<String>,
    pub fallback_locale: Option<String>,
}

pub fn validate_checkout_order_projection_response(
    tenant_id: Uuid,
    request: &ReadCheckoutOrderProjectionRequest,
    response: &OrderResponse,
) -> Result<(), PortError> {
    if tenant_id.is_nil()
        || request.checkout_operation_id.is_nil()
        || request.expected_order_id.is_nil()
        || request.expected_cart_id.is_nil()
        || response.tenant_id != tenant_id
        || response.id != request.expected_order_id
        || response.status_kind() == OrderStatusKind::Unknown
    {
        return Err(PortError::invariant_violation(
            "order.checkout_order_projection_invalid",
            "checkout order projection does not match the requested identity",
        ));
    }
    Ok(())
}

/// A selected settlement response must prove the exact requested Order and payment identity.
/// A contradictory response cannot authorize the consumer's next durable checkpoint.
pub fn validate_checkout_payment_settlement_response(
    tenant_id: Uuid,
    request: &SettleCheckoutOrderPaymentRequest,
    response: &OrderResponse,
) -> Result<(), PortError> {
    if tenant_id.is_nil()
        || request.order_id.is_nil()
        || response.tenant_id != tenant_id
        || response.id != request.order_id
        || !response.status_kind().has_financial_effect()
        || response.payment_id.as_deref() != Some(request.payment_reference.as_str())
        || response.payment_method.as_deref() != Some(request.payment_method.as_str())
    {
        return Err(PortError::invariant_violation(
            "order.checkout_payment_settlement_response_invalid",
            "checkout Order payment settlement response does not match the requested identity",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settlement_response_requires_exact_scope_status_and_payment() {
        let tenant_id = Uuid::new_v4();
        let request = SettleCheckoutOrderPaymentRequest {
            checkout_operation_id: Uuid::new_v4(),
            cart_id: Uuid::new_v4(),
            order_id: Uuid::new_v4(),
            payment_collection_id: Uuid::new_v4(),
            payment_reference: "reference".into(),
            payment_method: "manual".into(),
            locale: None,
            fallback_locale: None,
        };
        let now = chrono::Utc::now();
        let response = OrderResponse {
            id: request.order_id,
            tenant_id,
            status: "paid".into(),
            payment_id: Some(request.payment_reference.clone()),
            payment_method: Some(request.payment_method.clone()),
            channel_id: None,
            channel_slug: None,
            customer_id: None,
            currency_code: "EUR".into(),
            subtotal_amount: Decimal::ONE,
            adjustment_total: Decimal::ZERO,
            shipping_total: Decimal::ZERO,
            total_amount: Decimal::ONE,
            tax_total: Decimal::ZERO,
            tax_included: false,
            metadata: serde_json::json!({}),
            tracking_number: None,
            carrier: None,
            cancellation_reason: None,
            delivered_signature: None,
            created_at: now,
            updated_at: now,
            confirmed_at: Some(now),
            paid_at: Some(now),
            shipped_at: None,
            delivered_at: None,
            cancelled_at: None,
            line_items: vec![],
            adjustments: vec![],
            tax_lines: vec![],
        };
        let projection_request = ReadCheckoutOrderProjectionRequest {
            checkout_operation_id: request.checkout_operation_id,
            expected_cart_id: request.cart_id,
            expected_order_id: request.order_id,
            locale: None,
            fallback_locale: None,
        };
        validate_checkout_order_projection_response(tenant_id, &projection_request, &response)
            .unwrap();
        for invalid in [
            OrderResponse {
                tenant_id: Uuid::new_v4(),
                ..response.clone()
            },
            OrderResponse {
                id: Uuid::new_v4(),
                ..response.clone()
            },
            OrderResponse {
                status: "unknown".into(),
                ..response.clone()
            },
        ] {
            assert_eq!(
                validate_checkout_order_projection_response(
                    tenant_id,
                    &projection_request,
                    &invalid
                )
                .unwrap_err()
                .code,
                "order.checkout_order_projection_invalid"
            );
        }
        validate_checkout_payment_settlement_response(tenant_id, &request, &response).unwrap();
        for substituted in [
            OrderResponse {
                tenant_id: Uuid::new_v4(),
                ..response.clone()
            },
            OrderResponse {
                id: Uuid::new_v4(),
                ..response.clone()
            },
            OrderResponse {
                status: "confirmed".into(),
                ..response.clone()
            },
            OrderResponse {
                status: "unknown".into(),
                ..response.clone()
            },
            OrderResponse {
                payment_id: Some("different".into()),
                ..response.clone()
            },
            OrderResponse {
                payment_method: Some("different".into()),
                ..response.clone()
            },
        ] {
            assert_eq!(
                validate_checkout_payment_settlement_response(tenant_id, &request, &substituted)
                    .unwrap_err()
                    .code,
                "order.checkout_payment_settlement_response_invalid"
            );
        }
    }

    #[test]
    fn checkout_compensation_snapshot_round_trips_with_canonical_status() {
        let order_id = Uuid::new_v4();
        let snapshot = CheckoutOrderCompensationSnapshot {
            order_id,
            status: "cancelled".to_string(),
        };
        let value = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(value["order_id"], order_id.to_string());
        assert_eq!(value["status"], "cancelled");
        assert_eq!(
            serde_json::from_value::<CheckoutOrderCompensationSnapshot>(value).unwrap(),
            snapshot
        );
        assert_eq!(snapshot.status_kind(), OrderStatusKind::Cancelled);
        let unknown = CheckoutOrderCompensationSnapshot {
            status: "not_a_status".into(),
            ..snapshot
        };
        assert_eq!(unknown.status_kind(), OrderStatusKind::Unknown);
    }

    #[test]
    fn checkout_identity_snapshot_preserves_original_binding_facts() {
        let snapshot = CheckoutOrderIdentitySnapshot {
            checkout_operation_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            order_id: Uuid::new_v4(),
            source_cart_id: Some(Uuid::new_v4()),
            payment_collection_id: Some(Uuid::new_v4()),
            shipping_option_id: None,
            snapshot_hash: Some("snapshot-proof".into()),
            request_hash: Some("request-proof".into()),
        };
        assert_eq!(
            serde_json::from_str::<CheckoutOrderIdentitySnapshot>(
                &serde_json::to_string(&snapshot).unwrap()
            )
            .unwrap(),
            snapshot
        );
    }
}
