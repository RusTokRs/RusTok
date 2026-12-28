use std::sync::Arc;

use rustok_api::{PortContext, PortError};
use rustok_order_ports::{
    ApplyOrderChangeInput, ApplyOrderChangeRequest, OrderPostOrderCommandPort, OrderReadPort,
    ReadOrderChangeProjectionRequest,
};
use rustok_payment_ports::{
    CreateAdminRefundRequest, CreateRefundInput, ListPaymentCollectionProjectionsRequest,
    PaymentAdminReadPort, PaymentAdminRefundCommandPort, PaymentCollectionStatusKind,
    RefundStatusKind,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use super::post_order::{
    ApplyOrderChangeResult, ExchangeDifferenceRefundInput, PostOrderOrchestrationError,
    PostOrderOrchestrationResult,
};

#[derive(Debug, Error)]
pub enum OrderChangeOrchestrationError {
    #[error("order read owner port error: {0}")]
    OrderRead(PortError),
    #[error("order command owner port error: {0}")]
    OrderCommand(PortError),
    #[error("payment owner port error: {0}")]
    Payment(PortError),
    #[error(transparent)]
    PostOrder(#[from] PostOrderOrchestrationError),
}

pub type OrderChangeOrchestrationResult<T> = Result<T, OrderChangeOrchestrationError>;

/// Bind a transport-independent retry to this actor and the full order/refund input. The Order
/// owner still checks the change transition and stored command receipt.
pub fn order_change_apply_key(
    tenant_id: Uuid,
    actor_id: Uuid,
    change_id: Uuid,
    metadata: &serde_json::Value,
    difference: Option<&ExchangeDifferenceRefundInput>,
) -> String {
    let mut payload = serde_json::json!({
        "tenant_id": tenant_id,
        "actor_id": actor_id,
        "change_id": change_id,
        "metadata": metadata,
        "difference_refund": difference.map(|input| serde_json::json!({
            "amount": input.amount.normalize().to_string(),
            "reason": input.reason,
            "metadata": input.metadata,
        })),
    });
    payload.sort_all_objects();
    let digest = Sha256::digest(payload.to_string().as_bytes());
    // Established receipt namespace also used by native SSR; do not fork retry identity.
    format!(
        "commerce-graphql:apply-order-change:{}",
        hex::encode(digest)
    )
}

/// Same canonical cancel receipt identity for native and GraphQL callers.
pub fn order_change_cancel_key(
    tenant_id: Uuid,
    actor_id: Uuid,
    change_id: Uuid,
    input: &rustok_order_ports::CancelOrderChangeInput,
) -> String {
    let mut payload = serde_json::json!({
        "tenant_id": tenant_id,
        "actor_id": actor_id,
        "change_id": change_id,
        "reason": input.reason,
        "metadata": input.metadata,
    });
    payload.sort_all_objects();
    format!(
        "commerce:cancel-order-change:{}",
        hex::encode(Sha256::digest(payload.to_string().as_bytes()))
    )
}

/// Shared mounted-consumer proof for the cancellation reply. The receipt may
/// be replayed, but the selected owner must confirm this exact cancelled change.
pub fn validate_order_change_cancel_result(
    tenant_id: Uuid,
    change_id: Uuid,
    change: &rustok_order_ports::OrderChangeResponse,
) -> Result<(), PortError> {
    rustok_order_ports::validate_order_change_projection_response(
        tenant_id,
        &ReadOrderChangeProjectionRequest { change_id },
        change,
    )?;
    if change.status != "cancelled" {
        return Err(PortError::invariant_violation(
            "order.cancel_result_unverified",
            "Order cancel result is inconsistent",
        ));
    }
    Ok(())
}

fn validate_order_change_apply_result(
    tenant_id: Uuid,
    change_id: Uuid,
    order_id: Uuid,
    change_type: &str,
    change: &rustok_order_ports::OrderChangeResponse,
) -> Result<(), PortError> {
    rustok_order_ports::validate_order_change_projection_response(
        tenant_id,
        &ReadOrderChangeProjectionRequest { change_id },
        change,
    )?;
    if change.order_id != order_id
        || change.change_type != change_type
        || change.status != "applied"
    {
        return Err(PortError::invariant_violation(
            "order.apply_result_unverified",
            "Order apply result is inconsistent",
        ));
    }
    Ok(())
}

fn with_order_change_apply_action(
    metadata: Value,
    action: &'static str,
) -> PostOrderOrchestrationResult<Value> {
    let mut object = match metadata {
        Value::Null => serde_json::Map::new(),
        Value::Object(object) => object,
        _ => {
            return Err(PostOrderOrchestrationError::Validation(
                "metadata must be a JSON object".to_string(),
            ));
        }
    };
    object.insert(
        "apply_action".to_string(),
        Value::String(action.to_string()),
    );
    Ok(Value::Object(object))
}

fn decimal_from_exchange_value(
    value: &Value,
    field: &str,
) -> PostOrderOrchestrationResult<rust_decimal::Decimal> {
    let text = match value {
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        _ => {
            return Err(PostOrderOrchestrationError::Validation(format!(
                "{field} must be a decimal string or JSON number"
            )));
        }
    };
    text.parse::<rust_decimal::Decimal>().map_err(|error| {
        PostOrderOrchestrationError::Validation(format!(
            "{field} contains an invalid decimal value: {error}"
        ))
    })
}

fn difference_refund_from_applied_order_change(
    order_change: &rustok_order_ports::OrderChangeResponse,
) -> PostOrderOrchestrationResult<Option<ExchangeDifferenceRefundInput>> {
    let amount_value = order_change
        .preview
        .get("difference_refund_amount")
        .or_else(|| order_change.metadata.get("difference_refund_amount"))
        .or_else(|| order_change.preview.get("refund_amount"))
        .or_else(|| order_change.metadata.get("refund_amount"));
    let Some(amount_value) = amount_value else {
        return Ok(None);
    };

    let amount = decimal_from_exchange_value(amount_value, "difference_refund_amount")?;
    let reason = order_change
        .preview
        .get("difference_refund_reason")
        .or_else(|| order_change.metadata.get("difference_refund_reason"))
        .or_else(|| order_change.preview.get("refund_reason"))
        .or_else(|| order_change.metadata.get("refund_reason"))
        .and_then(Value::as_str)
        .map(str::to_string);

    Ok(Some(ExchangeDifferenceRefundInput {
        amount,
        reason,
        metadata: Value::Null,
    }))
}

fn with_exchange_refund_context(
    metadata: Value,
    change_id: Uuid,
) -> PostOrderOrchestrationResult<Value> {
    let mut object = match metadata {
        Value::Null => serde_json::Map::new(),
        Value::Object(object) => object,
        _ => {
            return Err(PostOrderOrchestrationError::Validation(
                "metadata must be a JSON object".to_string(),
            ));
        }
    };
    object.insert(
        "order_change_id".to_string(),
        Value::String(change_id.to_string()),
    );
    object.insert(
        "apply_action".to_string(),
        Value::String("exchange".to_string()),
    );
    Ok(Value::Object(object))
}

fn exchange_refund_fingerprint(input: Option<&ExchangeDifferenceRefundInput>) -> String {
    let mut payload = serde_json::json!(input.map(|refund| serde_json::json!({
        "amount": refund.amount.normalize().to_string(),
        "reason": refund.reason,
        "metadata": refund.metadata,
    })));
    payload.sort_all_objects();
    hex::encode(Sha256::digest(payload.to_string().as_bytes()))
}

fn exchange_refund_scope_unverified() -> OrderChangeOrchestrationError {
    OrderChangeOrchestrationError::Payment(PortError::invariant_violation(
        "payment.exchange_refund_scope_unverified",
        "Payment did not confirm the expected exchange refund",
    ))
}

fn exchange_payment_permission_required() -> OrderChangeOrchestrationError {
    OrderChangeOrchestrationError::Payment(PortError::forbidden(
        "payment.exchange_refund_permission_required",
        "Payment update permission is required for an exchange refund",
    ))
}

/// Routes order-change application through the correct post-order workflow.
///
/// Transport layers must not inspect `change_type` and duplicate exchange/claim
/// branching. Mounted REST, GraphQL and detached fixtures all inject selected
/// owner ports through `from_order_ports`.
pub struct OrderChangeOrchestrationService {
    order_reads: Arc<dyn OrderReadPort>,
    order_commands: Arc<dyn OrderPostOrderCommandPort>,
    payment_reads: Arc<dyn PaymentAdminReadPort>,
    refund_commands: Arc<dyn PaymentAdminRefundCommandPort>,
}

impl OrderChangeOrchestrationService {
    pub fn from_order_ports(
        order_reads: Arc<dyn OrderReadPort>,
        order_commands: Arc<dyn OrderPostOrderCommandPort>,
        payment_reads: Arc<dyn PaymentAdminReadPort>,
        refund_commands: Arc<dyn PaymentAdminRefundCommandPort>,
    ) -> Self {
        Self {
            order_reads,
            order_commands,
            payment_reads,
            refund_commands,
        }
    }

    /// Host-composed mounted transport entry point for order-owned read/apply operations.
    #[allow(clippy::too_many_arguments)]
    pub async fn apply_order_change_with_owner_ports(
        &self,
        tenant_id: Uuid,
        change_id: Uuid,
        order_read_context: PortContext,
        order_command_context: PortContext,
        can_refund: bool,
        difference_refund: Option<ExchangeDifferenceRefundInput>,
        metadata: Value,
    ) -> OrderChangeOrchestrationResult<ApplyOrderChangeResult> {
        if tenant_id.is_nil() || change_id.is_nil() {
            return Err(OrderChangeOrchestrationError::OrderRead(
                PortError::validation(
                    "commerce.order_change_owner_context_invalid",
                    "tenant_id and change_id must not be nil",
                ),
            ));
        }
        let tenant_identity = tenant_id.to_string();
        if order_read_context.tenant_id != tenant_identity {
            return Err(OrderChangeOrchestrationError::OrderRead(
                PortError::validation(
                    "commerce.order_change_owner_context_invalid",
                    "order change owner context is invalid",
                ),
            ));
        }
        if order_command_context.tenant_id != tenant_identity {
            return Err(OrderChangeOrchestrationError::OrderCommand(
                PortError::validation(
                    "commerce.order_change_owner_context_invalid",
                    "order change owner context is invalid",
                ),
            ));
        }

        let order_change = self
            .order_reads
            .read_order_change_projection(
                order_read_context,
                ReadOrderChangeProjectionRequest { change_id },
            )
            .await
            .map_err(OrderChangeOrchestrationError::OrderRead)?;

        rustok_order_ports::validate_order_change_projection_response(
            tenant_id,
            &ReadOrderChangeProjectionRequest { change_id },
            &order_change,
        )
        .map_err(OrderChangeOrchestrationError::OrderRead)?;
        let order_id = order_change.order_id;
        let change_type = order_change.change_type.clone();
        match order_change.change_type.as_str() {
            "exchange" => {
                let metadata = with_order_change_apply_action(metadata, "exchange")?;
                if !can_refund {
                    // Match the Order owner's shallow metadata patch for this preflight only.
                    // On a replay, also check the authoritative applied projection below.
                    let mut prospective = order_change.clone();
                    let mut merged = prospective
                        .metadata
                        .as_object()
                        .cloned()
                        .unwrap_or_default();
                    if let Some(patch) = metadata.as_object() {
                        merged.extend(patch.clone());
                    }
                    prospective.metadata = Value::Object(merged);
                    let proposed = match difference_refund.as_ref() {
                        Some(explicit) => Some(explicit.amount),
                        None => difference_refund_from_applied_order_change(&prospective)?
                            .map(|input| input.amount),
                    };
                    if proposed.is_some_and(|amount| amount > rust_decimal::Decimal::ZERO) {
                        return Err(exchange_payment_permission_required());
                    }
                }
                // Bind effect terms to the Order receipt for every transport and fixture.
                let effect_fingerprint =
                    Some(exchange_refund_fingerprint(difference_refund.as_ref()));
                let order_change = self
                    .order_commands
                    .apply_change(
                        order_command_context.clone(),
                        ApplyOrderChangeRequest {
                            change_id,
                            input: ApplyOrderChangeInput { metadata },
                            effect_fingerprint,
                        },
                    )
                    .await
                    .map_err(OrderChangeOrchestrationError::OrderCommand)?;
                validate_order_change_apply_result(
                    tenant_id,
                    change_id,
                    order_id,
                    &change_type,
                    &order_change,
                )
                .map_err(OrderChangeOrchestrationError::OrderCommand)?;
                let refund = self
                    .create_exchange_difference_refund(
                        order_command_context,
                        tenant_id,
                        &order_change,
                        difference_refund,
                        can_refund,
                    )
                    .await?;
                Ok(ApplyOrderChangeResult {
                    order_change,
                    refund,
                })
            }
            "claim" => {
                let metadata = with_order_change_apply_action(metadata, "claim")?;
                let order_change = self
                    .order_commands
                    .apply_change(
                        order_command_context,
                        ApplyOrderChangeRequest {
                            change_id,
                            input: ApplyOrderChangeInput { metadata },
                            effect_fingerprint: None,
                        },
                    )
                    .await
                    .map_err(OrderChangeOrchestrationError::OrderCommand)?;
                validate_order_change_apply_result(
                    tenant_id,
                    change_id,
                    order_id,
                    &change_type,
                    &order_change,
                )
                .map_err(OrderChangeOrchestrationError::OrderCommand)?;
                Ok(ApplyOrderChangeResult {
                    order_change,
                    refund: None,
                })
            }
            _ => {
                let order_change = self
                    .order_commands
                    .apply_change(
                        order_command_context,
                        ApplyOrderChangeRequest {
                            change_id,
                            input: ApplyOrderChangeInput { metadata },
                            effect_fingerprint: None,
                        },
                    )
                    .await
                    .map_err(OrderChangeOrchestrationError::OrderCommand)?;
                validate_order_change_apply_result(
                    tenant_id,
                    change_id,
                    order_id,
                    &change_type,
                    &order_change,
                )
                .map_err(OrderChangeOrchestrationError::OrderCommand)?;
                Ok(ApplyOrderChangeResult {
                    order_change,
                    refund: None,
                })
            }
        }
    }

    async fn create_exchange_difference_refund(
        &self,
        context: PortContext,
        tenant_id: Uuid,
        change: &rustok_order_ports::OrderChangeResponse,
        difference_refund: Option<ExchangeDifferenceRefundInput>,
        can_refund: bool,
    ) -> OrderChangeOrchestrationResult<Option<rustok_payment_ports::RefundResponse>> {
        let refund_input = match difference_refund {
            Some(input) => Some(input),
            None => difference_refund_from_applied_order_change(change)?,
        };
        let Some(refund_input) =
            refund_input.filter(|input| input.amount > rust_decimal::Decimal::ZERO)
        else {
            return Ok(None);
        };
        if !can_refund {
            return Err(exchange_payment_permission_required());
        }

        let mut read_context = context.clone();
        read_context.idempotency_key = None;
        read_context.correlation_id = format!("{}:exchange_payment_read", context.correlation_id);
        let page = self
            .payment_reads
            .list_payment_collection_projections(
                read_context,
                ListPaymentCollectionProjectionsRequest {
                    page: 1,
                    // Read up to two rows as well as the total: the owner can
                    // count and fetch in separate snapshots.
                    per_page: 2,
                    status: Some("captured".to_string()),
                    order_id: Some(change.order_id),
                    cart_id: None,
                    customer_id: None,
                },
            )
            .await
            .map_err(OrderChangeOrchestrationError::Payment)?;
        // The refund creation key is scoped to its collection at Payment. A
        // retry must not switch to a newer capture and create a second refund.
        if page.total > 1 || page.items.len() as u64 != page.total {
            return Err(OrderChangeOrchestrationError::Payment(PortError::conflict(
                "payment.exchange_refund_collection_ambiguous",
                "Exchange refund requires exactly one captured payment collection",
            )));
        }
        let collection = page.items.into_iter().next().ok_or_else(|| {
            PostOrderOrchestrationError::Validation(format!(
                "order {} has no captured payment collection",
                change.order_id
            ))
        })?;
        if collection.id.is_nil()
            || collection.tenant_id != tenant_id
            || collection.order_id != Some(change.order_id)
            || collection.status_kind() != PaymentCollectionStatusKind::Captured
        {
            return Err(exchange_refund_scope_unverified());
        }

        let change_id = change.id.to_string();
        let creation_key = format!("order_change:{change_id}:difference_refund");
        let refund = self
            .refund_commands
            .create_refund(
                context.with_idempotency_key(creation_key.clone()),
                CreateAdminRefundRequest {
                    collection_id: collection.id,
                    creation_key,
                    input: CreateRefundInput {
                        amount: refund_input.amount,
                        reason: refund_input
                            .reason
                            .or_else(|| Some("exchange_difference".into())),
                        metadata: with_exchange_refund_context(refund_input.metadata, change.id)?,
                    },
                },
            )
            .await
            .map_err(OrderChangeOrchestrationError::Payment)?;
        if refund.id.is_nil()
            || refund.tenant_id != tenant_id
            || refund.payment_collection_id != collection.id
            || refund.currency_code != collection.currency_code
            || refund.amount != refund_input.amount
            || refund
                .metadata
                .get("order_change_id")
                .and_then(Value::as_str)
                != Some(change_id.as_str())
            || !matches!(
                refund.status_kind(),
                RefundStatusKind::Pending | RefundStatusKind::Refunded
            )
        {
            return Err(exchange_refund_scope_unverified());
        }
        Ok(Some(refund))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn selected_order_change_command_reply_requires_exact_scope_and_lifecycle() {
        let tenant = Uuid::new_v4();
        let change_id = Uuid::new_v4();
        let order = Uuid::new_v4();
        let now = chrono::Utc::now();
        let mut response = rustok_order_ports::OrderChangeResponse {
            id: change_id,
            tenant_id: tenant,
            order_id: order,
            created_by: Uuid::new_v4(),
            change_type: "claim".into(),
            status: "applied".into(),
            description: None,
            preview: serde_json::json!({}),
            metadata: serde_json::json!({}),
            created_at: now,
            updated_at: now,
            applied_at: Some(now),
            cancelled_at: None,
        };
        assert!(
            validate_order_change_apply_result(tenant, change_id, order, "claim", &response)
                .is_ok()
        );
        assert!(
            validate_order_change_apply_result(
                tenant,
                change_id,
                Uuid::new_v4(),
                "claim",
                &response
            )
            .is_err()
        );
        assert!(
            validate_order_change_apply_result(tenant, change_id, order, "exchange", &response)
                .is_err()
        );
        assert!(validate_order_change_cancel_result(tenant, change_id, &response).is_err());
        response.status = "cancelled".into();
        assert!(validate_order_change_cancel_result(tenant, change_id, &response).is_ok());
        assert!(validate_order_change_cancel_result(tenant, Uuid::new_v4(), &response).is_err());
        assert!(validate_order_change_cancel_result(Uuid::new_v4(), change_id, &response).is_err());
        assert!(
            validate_order_change_apply_result(tenant, change_id, order, "claim", &response)
                .is_err()
        );
    }

    #[test]
    fn order_change_receipt_identity_is_canonical_and_bound_to_full_intent() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let change = Uuid::new_v4();
        let first = serde_json::json!({"z":2, "a":{"y":1,"x":0}});
        let equivalent = serde_json::json!({"a":{"x":0,"y":1},"z":2});
        let key = order_change_apply_key(tenant, actor, change, &first, None);
        assert_eq!(
            key,
            order_change_apply_key(tenant, actor, change, &equivalent, None)
        );
        assert_ne!(
            key,
            order_change_apply_key(tenant, Uuid::new_v4(), change, &equivalent, None)
        );
        assert_ne!(
            key,
            order_change_apply_key(tenant, actor, change, &serde_json::json!({"z":3}), None)
        );
        let cancel = rustok_order_ports::CancelOrderChangeInput {
            reason: Some("reason".into()),
            metadata: first,
        };
        let equivalent_cancel = rustok_order_ports::CancelOrderChangeInput {
            reason: cancel.reason.clone(),
            metadata: equivalent,
        };
        let cancel_key = order_change_cancel_key(tenant, actor, change, &cancel);
        assert_eq!(
            cancel_key,
            order_change_cancel_key(tenant, actor, change, &equivalent_cancel)
        );
        assert_ne!(
            cancel_key,
            order_change_cancel_key(
                tenant,
                actor,
                change,
                &rustok_order_ports::CancelOrderChangeInput {
                    reason: Some("other".into()),
                    metadata: cancel.metadata
                }
            )
        );
        assert_ne!(cancel_key, key);
    }

    use super::*;
    use rust_decimal::Decimal;

    // Moved from the retired executor to the actual selected refund parser.
    #[test]
    fn malformed_difference_refund_is_rejected() {
        let order_change = rustok_order_ports::OrderChangeResponse {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            order_id: Uuid::new_v4(),
            created_by: Uuid::new_v4(),
            change_type: "exchange".to_string(),
            status: "applied".to_string(),
            description: None,
            preview: serde_json::json!({ "difference_refund_amount": "not-a-decimal" }),
            metadata: serde_json::json!({}),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            applied_at: Some(chrono::Utc::now()),
            cancelled_at: None,
        };
        assert!(difference_refund_from_applied_order_change(&order_change).is_err());
    }

    // The duplicate explicit collection binding test already lives in
    // return_decision_owner_orchestration. Cover the new mandatory effect
    // identity instead of retaining duplicate native test code.
    #[test]
    fn exchange_receipt_fingerprint_binds_terms_and_canonicalizes_amount() {
        let original = ExchangeDifferenceRefundInput {
            amount: Decimal::new(1000, 2),
            reason: Some("exchange".into()),
            metadata: serde_json::json!({"a": 1, "b": 2}),
        };
        let expected = exchange_refund_fingerprint(Some(&original));
        let mut equivalent = original.clone();
        equivalent.amount = Decimal::new(10, 0);
        equivalent.metadata = serde_json::json!({"b": 2, "a": 1});
        assert_eq!(expected, exchange_refund_fingerprint(Some(&equivalent)));
        for changed in [
            ExchangeDifferenceRefundInput {
                amount: Decimal::new(11, 0),
                ..original.clone()
            },
            ExchangeDifferenceRefundInput {
                reason: None,
                ..original.clone()
            },
            ExchangeDifferenceRefundInput {
                metadata: serde_json::json!({"a": 9}),
                ..original
            },
        ] {
            assert_ne!(expected, exchange_refund_fingerprint(Some(&changed)));
        }
        assert_ne!(expected, exchange_refund_fingerprint(None));
    }
}
