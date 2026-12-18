use std::{collections::BTreeSet, sync::Arc};

use rustok_api::{PortContext, PortError};
use rustok_fulfillment::{
    FulfillmentReadPort, FulfillmentResponse, ListFulfillmentProjectionsRequest,
    MAX_SHIPMENT_STOCK_ITEMS,
};
use rustok_order::{
    CompleteOrderReturnInput, CompleteOrderReturnRequest, CreateOrderChangeInput,
    CreateOrderChangeRequest, CreateOrderReturnRequest, ListOrderReturnProjectionsRequest,
    OrderPostOrderCommandPort, OrderReadPort, OrderReturnResponse, ReadOrderProjectionRequest,
};
use rustok_payment::{
    CreateAdminRefundRequest, ListPaymentCollectionProjectionsRequest, PaymentAdminReadPort,
    PaymentAdminRefundCommandPort, ReadPaymentCollectionProjectionRequest,
    dto::{CreateRefundInput, PaymentCollectionStatusKind, RefundResponse, RefundStatusKind},
};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;
use validator::Validate;

use super::{
    post_order::{
        CreateReturnDecisionInput, PostOrderOrchestrationError, PostOrderOrchestrationResult,
        ReturnDecisionInput, ReturnDecisionResponse, ReturnRefundDecisionInput,
    },
    return_refund_value::{
        resolve_return_refund_amount, return_refundable_value,
        validate_return_quantities_were_shipped,
    },
};

#[derive(Debug, Error)]
pub enum ReturnDecisionOwnerOrchestrationError {
    #[error("order command owner port error: {0}")]
    OrderCommand(#[from] PortError),
    #[error("payment read owner port error: {0}")]
    PaymentRead(PortError),
    #[error("payment refund owner port error: {error}")]
    PaymentCommand {
        collection_id: Uuid,
        error: PortError,
    },
    #[error(transparent)]
    PostOrder(#[from] PostOrderOrchestrationError),
}

pub type ReturnDecisionOwnerOrchestrationResult<T> =
    Result<T, ReturnDecisionOwnerOrchestrationError>;

/// Mounted return-decision orchestration with owner-local reads/writes behind host-selected ports.
pub struct ReturnDecisionOwnerOrchestrationService {
    order_commands: Arc<dyn OrderPostOrderCommandPort>,
    payment_reads: Arc<dyn PaymentAdminReadPort>,
    fulfillment_reads: Arc<dyn FulfillmentReadPort>,
    order_reads: Option<Arc<dyn OrderReadPort>>,
    refund_commands: Arc<dyn PaymentAdminRefundCommandPort>,
}

impl ReturnDecisionOwnerOrchestrationService {
    pub fn new(
        order_commands: Arc<dyn OrderPostOrderCommandPort>,
        payment_reads: Arc<dyn PaymentAdminReadPort>,
        refund_commands: Arc<dyn PaymentAdminRefundCommandPort>,
        fulfillment_reads: Arc<dyn FulfillmentReadPort>,
    ) -> Self {
        Self {
            order_commands,
            payment_reads,
            fulfillment_reads,
            order_reads: None,
            refund_commands,
        }
    }

    /// Order owner read port used to value return refunds from the order's own line snapshot.
    /// Refund decisions fail closed when it is not configured.
    pub fn with_order_read_port(mut self, order_reads: Arc<dyn OrderReadPort>) -> Self {
        self.order_reads = Some(order_reads);
        self
    }

    #[tracing::instrument(
        skip(self, base_context, input),
        fields(
            tenant_id = %tenant_id,
            order_id = %order_id,
            action = %input.decision.action,
        ),
        err
    )]
    pub async fn create_return_decision(
        &self,
        base_context: PortContext,
        tenant_id: Uuid,
        order_id: Uuid,
        input: CreateReturnDecisionInput,
    ) -> ReturnDecisionOwnerOrchestrationResult<ReturnDecisionResponse> {
        if tenant_id.is_nil() {
            return Err(ReturnDecisionOwnerOrchestrationError::PostOrder(
                PostOrderOrchestrationError::Validation("tenant_id must not be nil".to_string()),
            ));
        }
        if order_id.is_nil() {
            return Err(ReturnDecisionOwnerOrchestrationError::PostOrder(
                PostOrderOrchestrationError::Validation("order_id must not be nil".to_string()),
            ));
        }
        // INVARIANT: fail-closed port context verification ensures caller tenant matches target tenant.
        if base_context.tenant_id != tenant_id.to_string() {
            return Err(ReturnDecisionOwnerOrchestrationError::OrderCommand(
                PortError::validation(
                    "commerce.return_decision_owner_context_invalid",
                    "return decision owner context is invalid",
                ),
            ));
        }
        tracing::debug!(
            boundary = "commerce_return_decision_owner_orchestration",
            %tenant_id,
            %order_id,
            action = %input.decision.action,
            "creating return decision"
        );

        input
            .validate()
            .map_err(|error| PostOrderOrchestrationError::Validation(error.to_string()))?;
        let action = normalize_decision_action(&input.decision.action)?;
        validate_decision_shape(&action, &input.decision)?;

        let decision_metadata = input.decision.metadata.clone();
        let create_context = command_context_for(&base_context, "create_return", order_id)?;
        let order_return = self
            .order_commands
            .create_return(
                create_context,
                CreateOrderReturnRequest {
                    order_id,
                    input: input.return_request,
                },
            )
            .await
            .map_err(ReturnDecisionOwnerOrchestrationError::OrderCommand)?;

        let (order_return, refund, order_change) = match action.as_str() {
            "return_only" => {
                let order_return = self
                    .complete_return_decision(
                        &base_context,
                        order_return.id,
                        None,
                        None,
                        None,
                        decision_metadata.clone(),
                    )
                    .await?;
                (order_return, None, None)
            }
            "refund" => {
                let refund_input = input.decision.refund.as_ref().ok_or_else(|| {
                    PostOrderOrchestrationError::Validation(
                        "refund decision requires refund details".to_string(),
                    )
                })?;
                let refund = self
                    .create_refund_for_return(
                        &base_context,
                        tenant_id,
                        order_id,
                        &order_return,
                        refund_input,
                    )
                    .await?;
                let order_return = self
                    .complete_return_decision(
                        &base_context,
                        order_return.id,
                        Some("refund"),
                        Some(refund.id),
                        None,
                        decision_metadata.clone(),
                    )
                    .await?;
                (order_return, Some(refund), None)
            }
            "exchange" => {
                let exchange_input = input.decision.exchange.as_ref().ok_or_else(|| {
                    PostOrderOrchestrationError::Validation(
                        "exchange decision requires exchange details".to_string(),
                    )
                })?;
                let change_context = command_context_for(&base_context, "create_change", order_id)?;
                let order_change = self
                    .order_commands
                    .create_change(
                        change_context,
                        CreateOrderChangeRequest {
                            order_id,
                            input: build_return_order_change_input(
                                "exchange",
                                exchange_input.description.clone(),
                                exchange_input.preview.clone(),
                                exchange_input.metadata.clone(),
                                order_return.id,
                            )?,
                        },
                    )
                    .await
                    .map_err(ReturnDecisionOwnerOrchestrationError::OrderCommand)?;
                let order_return = self
                    .complete_return_decision(
                        &base_context,
                        order_return.id,
                        Some("exchange"),
                        None,
                        Some(order_change.id),
                        decision_metadata.clone(),
                    )
                    .await?;
                (order_return, None, Some(order_change))
            }
            "claim" => {
                let claim_input = input.decision.claim.as_ref().ok_or_else(|| {
                    PostOrderOrchestrationError::Validation(
                        "claim decision requires claim details".to_string(),
                    )
                })?;
                let change_context = command_context_for(&base_context, "create_change", order_id)?;
                let order_change = self
                    .order_commands
                    .create_change(
                        change_context,
                        CreateOrderChangeRequest {
                            order_id,
                            input: build_return_order_change_input(
                                "claim",
                                claim_input.description.clone(),
                                claim_input.preview.clone(),
                                claim_input.metadata.clone(),
                                order_return.id,
                            )?,
                        },
                    )
                    .await
                    .map_err(ReturnDecisionOwnerOrchestrationError::OrderCommand)?;
                let order_return = self
                    .complete_return_decision(
                        &base_context,
                        order_return.id,
                        Some("claim"),
                        None,
                        Some(order_change.id),
                        decision_metadata.clone(),
                    )
                    .await?;
                (order_return, None, Some(order_change))
            }
            other => {
                return Err(PostOrderOrchestrationError::Validation(format!(
                    "unsupported return decision action: {other}"
                ))
                .into());
            }
        };

        Ok(ReturnDecisionResponse {
            action,
            order_return,
            refund,
            order_change,
            metadata: normalize_object_or_empty(decision_metadata, "decision.metadata")?,
        })
    }

    async fn complete_return_decision(
        &self,
        base_context: &PortContext,
        return_id: Uuid,
        resolution_type: Option<&str>,
        refund_id: Option<Uuid>,
        order_change_id: Option<Uuid>,
        metadata: Value,
    ) -> ReturnDecisionOwnerOrchestrationResult<OrderReturnResponse> {
        let context = command_context_for(base_context, "complete_return", return_id)?;
        self.order_commands
            .complete_return(
                context,
                CompleteOrderReturnRequest {
                    return_id,
                    input: CompleteOrderReturnInput {
                        resolution_type: resolution_type.map(str::to_string),
                        refund_id,
                        order_change_id,
                        metadata: normalize_object_or_empty(metadata, "decision.metadata")?,
                    },
                },
            )
            .await
            .map_err(ReturnDecisionOwnerOrchestrationError::OrderCommand)
    }

    async fn create_refund_for_return(
        &self,
        base_context: &PortContext,
        tenant_id: Uuid,
        order_id: Uuid,
        order_return: &OrderReturnResponse,
        input: &ReturnRefundDecisionInput,
    ) -> ReturnDecisionOwnerOrchestrationResult<RefundResponse> {
        let collection = match input.payment_collection_id {
            Some(id) => {
                let read_context =
                    owner_read_context_for(base_context, "read_refund_collection", id);
                let collection = self
                    .payment_reads
                    .read_payment_collection_projection(
                        read_context,
                        ReadPaymentCollectionProjectionRequest { collection_id: id },
                    )
                    .await
                    .map_err(ReturnDecisionOwnerOrchestrationError::PaymentRead)?;
                if collection.id != id {
                    return Err(ReturnDecisionOwnerOrchestrationError::PaymentRead(
                        unverified_refund_scope(),
                    ));
                }
                collection
            }
            None => {
                let read_context =
                    owner_read_context_for(base_context, "list_captured_collections", order_id);
                let page = self
                    .payment_reads
                    .list_payment_collection_projections(
                        read_context,
                        ListPaymentCollectionProjectionsRequest {
                            page: 1,
                            per_page: 1,
                            status: Some("captured".to_string()),
                            order_id: Some(order_id),
                            cart_id: None,
                            customer_id: None,
                        },
                    )
                    .await
                    .map_err(ReturnDecisionOwnerOrchestrationError::PaymentRead)?;
                page.items.into_iter().next().ok_or_else(|| {
                    PostOrderOrchestrationError::Validation(format!(
                        "order {order_id} has no captured payment collection for return refund"
                    ))
                })?
            }
        };

        let collection_id = collection.id;
        if collection_id.is_nil() || collection.tenant_id != tenant_id {
            return Err(ReturnDecisionOwnerOrchestrationError::PaymentRead(
                unverified_refund_scope(),
            ));
        }
        validate_return_payment_collection_order(collection.order_id, collection_id, order_id)?;
        if collection.status_kind() != PaymentCollectionStatusKind::Captured {
            return Err(ReturnDecisionOwnerOrchestrationError::PaymentCommand {
                collection_id,
                error: PortError::conflict(
                    "payment.invalid_transition",
                    "return refund requires a captured payment collection",
                ),
            });
        }

        let order_reads = self.order_reads.as_ref().ok_or_else(|| {
            ReturnDecisionOwnerOrchestrationError::OrderCommand(PortError::validation(
                "commerce.return_decision_order_read_port_missing",
                "return refund valuation requires an order read port",
            ))
        })?;
        let order = order_reads
            .read_order_projection(
                owner_read_context_for(base_context, "read_return_order", order_id),
                ReadOrderProjectionRequest {
                    order_id,
                    tenant_default_locale: None,
                },
            )
            .await
            .map_err(ReturnDecisionOwnerOrchestrationError::OrderCommand)?;
        let fulfillments = self
            .read_order_shipments(base_context, tenant_id, order_id)
            .await?;
        let other_returns = order_reads
            .list_order_return_projections(
                owner_read_context_for(base_context, "list_order_returns", order_id),
                ListOrderReturnProjectionsRequest {
                    page: 1,
                    per_page: 100,
                    order_id: Some(order_id),
                    status: None,
                },
            )
            .await
            .map_err(ReturnDecisionOwnerOrchestrationError::OrderCommand)?
            .items;
        validate_return_quantities_were_shipped(
            &order,
            order_return,
            &other_returns,
            &fulfillments,
        )?;
        let amount = resolve_return_refund_amount(
            input.amount,
            return_refundable_value(&order, order_return)?,
        )?;

        let return_id = order_return.id.to_string();
        // Preserve the durable creation key used by the former Payment workflow.
        let creation_key = format!("order_return:{return_id}:refund");
        let context = command_context_for(base_context, "create_return_refund", order_return.id)?
            .with_idempotency_key(creation_key.clone());
        let refund = self
            .refund_commands
            .create_refund(
                context,
                CreateAdminRefundRequest {
                    collection_id,
                    creation_key,
                    input: CreateRefundInput {
                        amount,
                        reason: input.reason.clone().or_else(|| order_return.reason.clone()),
                        metadata: attach_return_context(input.metadata.clone(), order_return.id)?,
                    },
                },
            )
            .await
            .map_err(
                |error| ReturnDecisionOwnerOrchestrationError::PaymentCommand {
                    collection_id,
                    error,
                },
            )?;
        if refund.id.is_nil()
            || refund.tenant_id != tenant_id
            || refund.payment_collection_id != collection_id
            || refund.amount != amount
            || refund.currency_code != collection.currency_code
            || refund
                .metadata
                .get("order_return_id")
                .and_then(Value::as_str)
                != Some(return_id.as_str())
            || !matches!(
                refund.status_kind(),
                RefundStatusKind::Pending | RefundStatusKind::Refunded
            )
        {
            return Err(ReturnDecisionOwnerOrchestrationError::PaymentCommand {
                collection_id,
                error: unverified_refund_scope(),
            });
        }
        Ok(refund)
    }

    async fn read_order_shipments(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        order_id: Uuid,
    ) -> PostOrderOrchestrationResult<Vec<FulfillmentResponse>> {
        const PAGE_SIZE: u64 = 100;
        const MAX_SHIPMENTS: u64 = 1024;
        let mut result = Vec::new();
        let mut expected_total = None;
        let mut shipment_ids = BTreeSet::new();
        let mut item_ids = BTreeSet::new();
        for page in 1..=MAX_SHIPMENTS.div_ceil(PAGE_SIZE) {
            let response = self
                .fulfillment_reads
                .list_fulfillment_projections(
                    owner_read_context_for(context, "list_return_shipments", order_id),
                    ListFulfillmentProjectionsRequest {
                        page,
                        per_page: PAGE_SIZE,
                        status: None,
                        order_id: Some(order_id),
                        customer_id: None,
                    },
                )
                .await
                .map_err(fulfillment_read_error)?;
            let total = *expected_total.get_or_insert(response.total);
            let expected_count = total.saturating_sub(result.len() as u64).min(PAGE_SIZE);
            if total > MAX_SHIPMENTS
                || response.total != total
                || response.items.len() as u64 != expected_count
            {
                return Err(invalid_shipment_scope());
            }

            for shipment in response.items {
                let mut order_lines = BTreeSet::new();
                if shipment.tenant_id != tenant_id
                    || shipment.order_id != order_id
                    || shipment.id.is_nil()
                    || !shipment_ids.insert(shipment.id)
                    || shipment.items.len() > MAX_SHIPMENT_STOCK_ITEMS
                    || shipment.items.iter().any(|item| {
                        item.id.is_nil()
                            || !item_ids.insert(item.id)
                            || item.fulfillment_id != shipment.id
                            || item.order_line_item_id.is_nil()
                            || !order_lines.insert(item.order_line_item_id)
                            || item.quantity <= 0
                            || !(0..=item.quantity).contains(&item.shipped_quantity)
                            || !(0..=item.shipped_quantity).contains(&item.delivered_quantity)
                    })
                {
                    return Err(invalid_shipment_scope());
                }
                result.push(shipment);
            }

            if result.len() as u64 == total {
                return Ok(result);
            }
        }
        Err(invalid_shipment_scope())
    }
}

fn unverified_refund_scope() -> PortError {
    PortError::invariant_violation(
        "return_decision.refund_scope_unverified",
        "Payment returned an unverified refund scope",
    )
}

fn fulfillment_read_error(error: PortError) -> PostOrderOrchestrationError {
    PostOrderOrchestrationError::OwnerPort {
        owner: "fulfillment",
        error,
    }
}

fn invalid_shipment_scope() -> PostOrderOrchestrationError {
    fulfillment_read_error(PortError::invariant_violation(
        "return_decision.fulfillment_scope_unverified",
        "cannot verify the complete shipment history for the return",
    ))
}

fn validate_return_payment_collection_order(
    collection_order_id: Option<Uuid>,
    collection_id: Uuid,
    order_id: Uuid,
) -> PostOrderOrchestrationResult<Uuid> {
    if collection_order_id != Some(order_id) {
        return Err(PostOrderOrchestrationError::Validation(format!(
            "payment collection {collection_id} is not attached to order {order_id}"
        )));
    }
    Ok(collection_id)
}

fn owner_read_context_for(
    base: &PortContext,
    operation: &'static str,
    resource_id: Uuid,
) -> PortContext {
    let mut context = base.clone();
    context.correlation_id = format!("{}:{operation}:{resource_id}", base.correlation_id);
    context.idempotency_key = None;
    context
}

fn command_context_for(
    base: &PortContext,
    operation: &'static str,
    resource_id: Uuid,
) -> Result<PortContext, PortError> {
    let Some(root_idempotency_key) = base
        .idempotency_key
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    else {
        return Err(PortError::validation(
            "commerce.return_decision_owner_context_invalid",
            "return decision owner context is invalid",
        ));
    };
    let mut context = base.clone();
    context.correlation_id = format!("{}:{operation}:{resource_id}", base.correlation_id);
    let derived = {
        use sha2::{Digest, Sha256};
        let material = format!("v1:{root_idempotency_key}:{operation}:{resource_id}");
        let digest = Sha256::digest(material.as_bytes());
        format!("return-decision-{}-{operation}", hex::encode(digest))
    };
    context.idempotency_key = Some(derived);
    Ok(context)
}

fn normalize_decision_action(action: &str) -> PostOrderOrchestrationResult<String> {
    let normalized = action.trim().to_ascii_lowercase().replace('-', "_");
    match normalized.as_str() {
        "none" | "return" | "return_only" => Ok("return_only".to_string()),
        "refund" => Ok("refund".to_string()),
        "exchange" => Ok("exchange".to_string()),
        "claim" => Ok("claim".to_string()),
        _ => Err(PostOrderOrchestrationError::Validation(
            "return decision action must be one of return_only, refund, exchange, claim"
                .to_string(),
        )),
    }
}

fn validate_decision_shape(
    action: &str,
    decision: &ReturnDecisionInput,
) -> PostOrderOrchestrationResult<()> {
    if let Some(refund) = &decision.refund {
        if let Some(payment_collection_id) = refund.payment_collection_id {
            if payment_collection_id.is_nil() {
                return Err(PostOrderOrchestrationError::Validation(
                    "payment_collection_id must not be nil".to_string(),
                ));
            }
        }
    }
    if action != "refund" && decision.refund.is_some() {
        return Err(PostOrderOrchestrationError::Validation(
            "refund details are only allowed for refund decisions".to_string(),
        ));
    }
    if action != "exchange" && decision.exchange.is_some() {
        return Err(PostOrderOrchestrationError::Validation(
            "exchange details are only allowed for exchange decisions".to_string(),
        ));
    }
    if action != "claim" && decision.claim.is_some() {
        return Err(PostOrderOrchestrationError::Validation(
            "claim details are only allowed for claim decisions".to_string(),
        ));
    }
    Ok(())
}

fn build_return_order_change_input(
    change_type: &str,
    description: Option<String>,
    preview: Value,
    metadata: Value,
    return_id: Uuid,
) -> PostOrderOrchestrationResult<CreateOrderChangeInput> {
    Ok(CreateOrderChangeInput {
        change_type: change_type.to_string(),
        description,
        preview: attach_return_order_change_context(preview, return_id, change_type)?,
        metadata: attach_return_order_change_context(metadata, return_id, change_type)?,
    })
}

fn attach_return_order_change_context(
    value: Value,
    return_id: Uuid,
    change_type: &str,
) -> PostOrderOrchestrationResult<Value> {
    let mut object = match attach_return_context(value, return_id)? {
        Value::Object(object) => object,
        _ => {
            return Err(PostOrderOrchestrationError::Validation(
                "attach_return_context did not return a JSON object".to_string(),
            ));
        }
    };
    object.insert(
        "return_decision_action".to_string(),
        Value::String(change_type.to_string()),
    );
    object.insert(
        "return_decision_source".to_string(),
        Value::String("rustok-commerce".to_string()),
    );
    Ok(Value::Object(object))
}

fn attach_return_context(value: Value, return_id: Uuid) -> PostOrderOrchestrationResult<Value> {
    let mut object = match normalize_object_or_empty(value, "metadata")? {
        Value::Object(object) => object,
        _ => {
            return Err(PostOrderOrchestrationError::Validation(
                "normalize did not return a JSON object".to_string(),
            ));
        }
    };
    object.insert(
        "order_return_id".to_string(),
        Value::String(return_id.to_string()),
    );
    Ok(Value::Object(object))
}

fn normalize_object_or_empty(value: Value, field: &str) -> PostOrderOrchestrationResult<Value> {
    match value {
        Value::Null => Ok(serde_json::json!({})),
        Value::Object(_) => Ok(value),
        _ => Err(PostOrderOrchestrationError::Validation(format!(
            "{field} must be a JSON object"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_refund_collection_must_be_attached_to_target_order() {
        let collection_id = Uuid::new_v4();
        let order_id = Uuid::new_v4();

        assert!(validate_return_payment_collection_order(None, collection_id, order_id).is_err());
        assert!(
            validate_return_payment_collection_order(Some(Uuid::new_v4()), collection_id, order_id)
                .is_err()
        );
        assert_eq!(
            validate_return_payment_collection_order(Some(order_id), collection_id, order_id)
                .unwrap(),
            collection_id
        );
    }

    #[test]
    fn validate_decision_shape_rejects_nil_payment_collection_id() {
        let decision = ReturnDecisionInput {
            action: "refund".to_string(),
            refund: Some(ReturnRefundDecisionInput {
                payment_collection_id: Some(Uuid::nil()),
                amount: None,
                reason: None,
                metadata: serde_json::json!({}),
            }),
            exchange: None,
            claim: None,
            metadata: serde_json::json!({}),
        };
        let err = validate_decision_shape("refund", &decision).unwrap_err();
        assert!(
            matches!(err, PostOrderOrchestrationError::Validation(msg) if msg.contains("payment_collection_id"))
        );
    }
}
