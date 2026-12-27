use std::{sync::Arc, time::Duration};

use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_core::events::TransactionalEventBus;
use rustok_order::dto::{
    ApplyOrderChangeInput, CompleteOrderReturnInput, CreateOrderChangeInput,
    CreateOrderReturnInput, OrderChangeResponse, OrderReturnResponse,
};
use rustok_payment::dto::{CreateRefundInput, ListPaymentCollectionsInput, RefundResponse};
use rustok_payment::providers::PaymentProviderRegistry;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::instrument;
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use rustok_order::OrderService;
use rustok_payment::PaymentService;

use rustok_fulfillment_ports::FulfillmentReadPort;

use super::payment_orchestration::{PaymentOrchestrationError, PaymentOrchestrationService};
use super::return_refund_value::{
    read_return_shipment_history, resolve_return_refund_amount, return_refundable_value,
    validate_return_quantities_were_shipped,
};

#[derive(Debug, Error)]
pub enum PostOrderOrchestrationError {
    #[error("order error: {0}")]
    Order(#[from] rustok_order::error::OrderError),
    #[error("payment error: {0}")]
    Payment(#[from] rustok_payment::error::PaymentError),
    #[error("payment orchestration error: {0}")]
    PaymentOrchestration(#[from] PaymentOrchestrationError),
    #[error("owner port error ({owner}): {error}")]
    OwnerPort {
        owner: &'static str,
        error: PortError,
    },
    #[error("validation error: {0}")]
    Validation(String),
}

pub type PostOrderOrchestrationResult<T> = Result<T, PostOrderOrchestrationError>;

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateReturnDecisionInput {
    pub return_request: CreateOrderReturnInput,
    pub decision: ReturnDecisionInput,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReturnDecisionInput {
    #[validate(length(min = 1, max = 32))]
    pub action: String,
    pub refund: Option<ReturnRefundDecisionInput>,
    pub exchange: Option<ReturnExchangeDecisionInput>,
    pub claim: Option<ReturnClaimDecisionInput>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReturnRefundDecisionInput {
    pub payment_collection_id: Option<Uuid>,
    pub amount: Option<Decimal>,
    #[validate(length(max = 255))]
    pub reason: Option<String>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReturnExchangeDecisionInput {
    #[validate(length(max = 2000))]
    pub description: Option<String>,
    pub preview: Value,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReturnClaimDecisionInput {
    #[validate(length(max = 2000))]
    pub description: Option<String>,
    pub preview: Value,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReturnDecisionResponse {
    pub action: String,
    pub order_return: OrderReturnResponse,
    pub refund: Option<RefundResponse>,
    pub order_change: Option<OrderChangeResponse>,
    pub metadata: Value,
}

pub struct PostOrderOrchestrationService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    payment_provider_registry: PaymentProviderRegistry,
    fulfillment_reads: Option<Arc<dyn FulfillmentReadPort>>,
}

impl PostOrderOrchestrationService {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            db,
            event_bus,
            payment_provider_registry: PaymentProviderRegistry::with_manual_provider(),
            fulfillment_reads: None,
        }
    }

    pub fn with_payment_provider_registry(
        mut self,
        payment_provider_registry: PaymentProviderRegistry,
    ) -> Self {
        self.payment_provider_registry = payment_provider_registry;
        self
    }

    /// Embedded return-refund callers must explicitly supply the selected shipment reader.
    /// Exchange/claim-only callers need no Fulfillment authority.
    pub fn with_fulfillment_read_port(mut self, reader: Arc<dyn FulfillmentReadPort>) -> Self {
        self.fulfillment_reads = Some(reader);
        self
    }

    #[instrument(skip(self, idempotency_key, input))]
    pub async fn create_return_decision(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        idempotency_key: impl Into<String>,
        input: CreateReturnDecisionInput,
    ) -> PostOrderOrchestrationResult<ReturnDecisionResponse> {
        input
            .validate()
            .map_err(|error| PostOrderOrchestrationError::Validation(error.to_string()))?;

        let idempotency_key = normalize_command_idempotency_key(idempotency_key)?;
        let action = normalize_decision_action(&input.decision.action)?;
        validate_decision_shape(&action, &input.decision)?;
        if action == "refund" && self.fulfillment_reads.is_none() {
            return Err(fulfillment_reader_unavailable());
        }

        let decision_metadata = input.decision.metadata.clone();
        let order_service = OrderService::new(self.db.clone(), self.event_bus.clone());
        let order_return = order_service
            .create_return(
                tenant_id,
                actor_id,
                order_id,
                derive_command_idempotency_key(idempotency_key.as_str(), "create_return", order_id),
                input.return_request,
            )
            .await?;

        let (order_return, refund, order_change) = match action.as_str() {
            "return_only" => {
                let order_return = complete_return_decision(
                    &order_service,
                    tenant_id,
                    actor_id,
                    order_return.id,
                    None,
                    None,
                    None,
                    decision_metadata.clone(),
                    idempotency_key.as_str(),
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
                        tenant_id,
                        actor_id,
                        order_id,
                        &order_return,
                        refund_input,
                    )
                    .await?;
                let order_return = complete_return_decision(
                    &order_service,
                    tenant_id,
                    actor_id,
                    order_return.id,
                    Some("refund"),
                    Some(refund.id),
                    None,
                    decision_metadata.clone(),
                    idempotency_key.as_str(),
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
                let order_change = order_service
                    .create_order_change(
                        tenant_id,
                        actor_id,
                        order_id,
                        derive_command_idempotency_key(
                            idempotency_key.as_str(),
                            "create_order_change",
                            order_id,
                        ),
                        build_return_order_change_input(
                            "exchange",
                            exchange_input.description.clone(),
                            exchange_input.preview.clone(),
                            exchange_input.metadata.clone(),
                            order_return.id,
                        )?,
                    )
                    .await?;
                let order_return = complete_return_decision(
                    &order_service,
                    tenant_id,
                    actor_id,
                    order_return.id,
                    Some("exchange"),
                    None,
                    Some(order_change.id),
                    decision_metadata.clone(),
                    idempotency_key.as_str(),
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
                let order_change = order_service
                    .create_order_change(
                        tenant_id,
                        actor_id,
                        order_id,
                        derive_command_idempotency_key(
                            idempotency_key.as_str(),
                            "create_order_change",
                            order_id,
                        ),
                        build_return_order_change_input(
                            "claim",
                            claim_input.description.clone(),
                            claim_input.preview.clone(),
                            claim_input.metadata.clone(),
                            order_return.id,
                        )?,
                    )
                    .await?;
                let order_return = complete_return_decision(
                    &order_service,
                    tenant_id,
                    actor_id,
                    order_return.id,
                    Some("claim"),
                    None,
                    Some(order_change.id),
                    decision_metadata.clone(),
                    idempotency_key.as_str(),
                )
                .await?;
                (order_return, None, Some(order_change))
            }
            other => {
                return Err(PostOrderOrchestrationError::Validation(format!(
                    "unsupported return decision action: {other}"
                )));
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

    async fn create_refund_for_return(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        order_return: &OrderReturnResponse,
        input: &ReturnRefundDecisionInput,
    ) -> PostOrderOrchestrationResult<RefundResponse> {
        let payment_service = PaymentService::new(self.db.clone());
        let collection_id = match input.payment_collection_id {
            Some(id) => {
                let collection = payment_service.get_collection(tenant_id, id).await?;
                validate_return_payment_collection_order(collection.order_id, id, order_id)?
            }
            None => {
                let (collections, _) = payment_service
                    .list_collections(
                        tenant_id,
                        ListPaymentCollectionsInput {
                            page: 1,
                            per_page: 1,
                            status: Some("captured".to_string()),
                            order_id: Some(order_id),
                            cart_id: None,
                            customer_id: None,
                        },
                    )
                    .await?;
                collections
                    .into_iter()
                    .next()
                    .map(|collection| collection.id)
                    .ok_or_else(|| {
                        PostOrderOrchestrationError::Validation(format!(
                            "order {order_id} has no captured payment collection for return refund"
                        ))
                    })?
            }
        };

        let order = OrderService::new(self.db.clone(), self.event_bus.clone())
            .get_order(tenant_id, order_id)
            .await?;
        let reader = self
            .fulfillment_reads
            .as_ref()
            .ok_or_else(fulfillment_reader_unavailable)?;
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(actor_id.to_string()),
            "und",
            format!("commerce-return-refund:{order_id}:list_return_shipments:{order_id}"),
        )
        .with_deadline(Duration::from_secs(2));
        let fulfillments =
            read_return_shipment_history(reader.as_ref(), &context, tenant_id, order_id).await?;
        let (other_returns, _) = OrderService::new(self.db.clone(), self.event_bus.clone())
            .list_returns(
                tenant_id,
                rustok_order::dto::ListOrderReturnsInput {
                    page: 1,
                    per_page: 100,
                    order_id: Some(order_id),
                    status: None,
                },
            )
            .await?;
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

        PaymentOrchestrationService::new(self.db.clone())
            .with_provider_registry(self.payment_provider_registry.clone())
            .create_refund(
                tenant_id,
                collection_id,
                CreateRefundInput {
                    amount,
                    reason: input.reason.clone().or_else(|| order_return.reason.clone()),
                    metadata: attach_return_context(input.metadata.clone(), order_return.id)?,
                },
            )
            .await
            .map_err(Into::into)
    }

    /// Apply an exchange order change: transition the order change to `applied`
    /// and optionally create a difference refund if the exchange results in a
    /// price difference favouring the customer.
    pub async fn apply_exchange_order_change(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        change_id: Uuid,
        idempotency_key: impl Into<String>,
        difference_refund: Option<ExchangeDifferenceRefundInput>,
        metadata: Value,
    ) -> PostOrderOrchestrationResult<ApplyOrderChangeResult> {
        let order_service = OrderService::new(self.db.clone(), self.event_bus.clone());
        let idempotency_key = normalize_command_idempotency_key(idempotency_key)?;

        let mut apply_metadata = normalize_object_or_empty(metadata, "metadata")?;
        if let Value::Object(ref mut obj) = apply_metadata {
            obj.insert(
                "apply_action".to_string(),
                Value::String("exchange".to_string()),
            );
        }

        let order_change = order_service
            .apply_order_change(
                tenant_id,
                actor_id,
                change_id,
                derive_command_idempotency_key(
                    idempotency_key.as_str(),
                    "apply_order_change",
                    change_id,
                ),
                ApplyOrderChangeInput {
                    metadata: apply_metadata,
                },
            )
            .await?;

        let refund_input = match difference_refund {
            Some(input) => Some(input),
            None => difference_refund_from_order_change(&order_change)?,
        };

        let refund = if let Some(refund_input) = refund_input {
            if refund_input.amount > Decimal::ZERO {
                let payment_service = PaymentService::new(self.db.clone());
                let collection_id =
                    resolve_order_payment_collection(&payment_service, tenant_id, order_id).await?;
                let refund = PaymentOrchestrationService::new(self.db.clone())
                    .with_provider_registry(self.payment_provider_registry.clone())
                    .create_refund(
                        tenant_id,
                        collection_id,
                        CreateRefundInput {
                            amount: refund_input.amount,
                            reason: refund_input
                                .reason
                                .or_else(|| Some("exchange_difference".to_string())),
                            metadata: attach_order_change_context(
                                refund_input.metadata,
                                change_id,
                                "exchange",
                            )?,
                        },
                    )
                    .await?;
                Some(refund)
            } else {
                None
            }
        } else {
            None
        };

        Ok(ApplyOrderChangeResult {
            order_change,
            refund,
        })
    }

    /// Apply a claim order change: transition the order change to `applied`
    /// without creating a refund (free replacement for the customer).
    pub async fn apply_claim_order_change(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        change_id: Uuid,
        idempotency_key: impl Into<String>,
        metadata: Value,
    ) -> PostOrderOrchestrationResult<ApplyOrderChangeResult> {
        let order_service = OrderService::new(self.db.clone(), self.event_bus.clone());
        let idempotency_key = normalize_command_idempotency_key(idempotency_key)?;

        let mut apply_metadata = normalize_object_or_empty(metadata, "metadata")?;
        if let Value::Object(ref mut obj) = apply_metadata {
            obj.insert(
                "apply_action".to_string(),
                Value::String("claim".to_string()),
            );
        }

        let order_change = order_service
            .apply_order_change(
                tenant_id,
                actor_id,
                change_id,
                derive_command_idempotency_key(
                    idempotency_key.as_str(),
                    "apply_order_change",
                    change_id,
                ),
                ApplyOrderChangeInput {
                    metadata: apply_metadata,
                },
            )
            .await?;

        Ok(ApplyOrderChangeResult {
            order_change,
            refund: None,
        })
    }
}

fn fulfillment_reader_unavailable() -> PostOrderOrchestrationError {
    PostOrderOrchestrationError::OwnerPort {
        owner: "fulfillment",
        error: PortError::unavailable(
            "post_order.fulfillment_read_unavailable",
            "return refund requires a selected Fulfillment shipment reader",
        ),
    }
}

fn normalize_command_idempotency_key(
    value: impl Into<String>,
) -> PostOrderOrchestrationResult<String> {
    let value = value.into().trim().to_string();
    if value.is_empty() || value.len() > 191 {
        return Err(PostOrderOrchestrationError::Validation(
            "idempotency key must contain 1 to 191 bytes".to_string(),
        ));
    }
    Ok(value)
}

fn derive_command_idempotency_key(root: &str, operation: &str, resource_id: Uuid) -> String {
    let payload = format!("order-post-order/v1/{root}:{operation}:{resource_id}");
    hex::encode(Sha256::digest(payload.as_bytes()))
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

async fn complete_return_decision(
    order_service: &OrderService,
    tenant_id: Uuid,
    actor_id: Uuid,
    return_id: Uuid,
    resolution_type: Option<&str>,
    refund_id: Option<Uuid>,
    order_change_id: Option<Uuid>,
    metadata: Value,
    root_idempotency_key: &str,
) -> PostOrderOrchestrationResult<OrderReturnResponse> {
    order_service
        .complete_return(
            tenant_id,
            actor_id,
            return_id,
            derive_command_idempotency_key(root_idempotency_key, "complete_return", return_id),
            CompleteOrderReturnInput {
                resolution_type: resolution_type.map(str::to_string),
                refund_id,
                order_change_id,
                metadata: normalize_object_or_empty(metadata, "decision.metadata")?,
            },
        )
        .await
        .map_err(Into::into)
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

fn difference_refund_from_order_change(
    order_change: &OrderChangeResponse,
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

    let amount = decimal_from_json_value(amount_value, "difference_refund_amount")?;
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

fn decimal_from_json_value(value: &Value, field: &str) -> PostOrderOrchestrationResult<Decimal> {
    let text = match value {
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        _ => {
            return Err(PostOrderOrchestrationError::Validation(format!(
                "{field} must be a decimal string or JSON number"
            )));
        }
    };
    text.parse::<Decimal>().map_err(|error| {
        PostOrderOrchestrationError::Validation(format!(
            "{field} contains an invalid decimal value: {error}"
        ))
    })
}

/// Input for an optional difference refund when applying an exchange order change.
#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ExchangeDifferenceRefundInput {
    pub amount: Decimal,
    #[validate(length(max = 255))]
    pub reason: Option<String>,
    pub metadata: Value,
}

/// Result of applying an exchange or claim order change.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ApplyOrderChangeResult {
    pub order_change: OrderChangeResponse,
    pub refund: Option<RefundResponse>,
}

async fn resolve_order_payment_collection(
    payment_service: &PaymentService,
    tenant_id: Uuid,
    order_id: Uuid,
) -> PostOrderOrchestrationResult<Uuid> {
    let (collections, _) = payment_service
        .list_collections(
            tenant_id,
            ListPaymentCollectionsInput {
                page: 1,
                per_page: 1,
                status: Some("captured".to_string()),
                order_id: Some(order_id),
                cart_id: None,
                customer_id: None,
            },
        )
        .await?;
    collections
        .into_iter()
        .next()
        .map(|collection| collection.id)
        .ok_or_else(|| {
            PostOrderOrchestrationError::Validation(format!(
                "order {order_id} has no captured payment collection"
            ))
        })
}

fn attach_order_change_context(
    value: Value,
    change_id: Uuid,
    apply_action: &str,
) -> PostOrderOrchestrationResult<Value> {
    let mut object = match normalize_object_or_empty(value, "metadata")? {
        Value::Object(object) => object,
        _ => {
            return Err(PostOrderOrchestrationError::Validation(
                "normalize did not return a JSON object".to_string(),
            ));
        }
    };
    object.insert(
        "order_change_id".to_string(),
        Value::String(change_id.to_string()),
    );
    object.insert(
        "apply_action".to_string(),
        Value::String(apply_action.to_string()),
    );
    Ok(Value::Object(object))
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
    fn malformed_difference_refund_is_rejected() {
        let order_change = OrderChangeResponse {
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

        assert!(difference_refund_from_order_change(&order_change).is_err());
    }
}
