use std::sync::Arc;

use rustok_api::{PortContext, PortError};
use rustok_core::events::TransactionalEventBus;
use rustok_order::{
    ApplyOrderChangeInput, ApplyOrderChangeRequest, OrderPostOrderCommandPort, OrderReadPort,
    OrderService, ReadOrderChangeProjectionRequest, in_process_order_post_order_command_port,
    in_process_order_read_port,
};
use rustok_payment::providers::PaymentProviderRegistry;
use rustok_payment::{
    CreateAdminRefundRequest, CreateRefundInput, ListPaymentCollectionProjectionsRequest,
    PaymentAdminReadPort, PaymentAdminReadRuntime, PaymentAdminRefundCommandPort,
    PaymentAdminRefundCommandRuntime,
    dto::{PaymentCollectionStatusKind, RefundStatusKind},
};
use sea_orm::DatabaseConnection;
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use super::post_order::{
    ApplyOrderChangeResult, ExchangeDifferenceRefundInput, PostOrderOrchestrationError,
    PostOrderOrchestrationResult, PostOrderOrchestrationService,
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
    order_change: &rustok_order::OrderChangeResponse,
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
/// branching. Mounted REST and GraphQL inject host-selected owner ports through
/// `from_order_ports`; directly embedded compatibility callers retain the legacy
/// entrypoint until their separate compatibility cleanup is complete.
pub struct OrderChangeOrchestrationService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    order_reads: Arc<dyn OrderReadPort>,
    order_commands: Arc<dyn OrderPostOrderCommandPort>,
    payment_provider_registry: PaymentProviderRegistry,
    payment_reads: Arc<dyn PaymentAdminReadPort>,
    refund_commands: Arc<dyn PaymentAdminRefundCommandPort>,
    bind_refund_to_order_receipt: bool,
}

impl OrderChangeOrchestrationService {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        let order_reads = in_process_order_read_port(db.clone(), event_bus.clone());
        let order_commands =
            in_process_order_post_order_command_port(db.clone(), event_bus.clone());
        let payment_reads = PaymentAdminReadRuntime::in_process(db.clone()).read_port();
        let refund_commands = PaymentAdminRefundCommandRuntime::in_process(
            db.clone(),
            PaymentProviderRegistry::with_manual_provider(),
        )
        .command_port();
        Self::from_order_ports(
            db,
            event_bus,
            order_reads,
            order_commands,
            payment_reads,
            refund_commands,
        )
    }

    pub fn from_order_ports(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        order_reads: Arc<dyn OrderReadPort>,
        order_commands: Arc<dyn OrderPostOrderCommandPort>,
        payment_reads: Arc<dyn PaymentAdminReadPort>,
        refund_commands: Arc<dyn PaymentAdminRefundCommandPort>,
    ) -> Self {
        Self {
            db,
            event_bus,
            order_reads,
            order_commands,
            payment_reads,
            refund_commands,
            bind_refund_to_order_receipt: false,
            payment_provider_registry: PaymentProviderRegistry::with_manual_provider(),
        }
    }

    /// Keep the caller's REST key while making changed refund terms conflict
    /// with the Order receipt, even when Payment never reserved the first refund.
    pub(crate) fn bind_refund_to_order_receipt(mut self) -> Self {
        self.bind_refund_to_order_receipt = true;
        self
    }

    pub fn with_payment_provider_registry(
        mut self,
        payment_provider_registry: PaymentProviderRegistry,
    ) -> Self {
        self.payment_provider_registry = payment_provider_registry;
        self
    }

    /// Legacy compatibility entry point retained for directly embedded callers.
    pub async fn apply_order_change(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        change_id: Uuid,
        idempotency_key: impl Into<String>,
        difference_refund: Option<ExchangeDifferenceRefundInput>,
        metadata: Value,
    ) -> PostOrderOrchestrationResult<ApplyOrderChangeResult> {
        if tenant_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if actor_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "actor_id must not be nil".to_string(),
            ));
        }
        if change_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "change_id must not be nil".to_string(),
            ));
        }
        let order_service = OrderService::new(self.db.clone(), self.event_bus.clone());
        let order_change = order_service.get_order_change(tenant_id, change_id).await?;
        let idempotency_key = idempotency_key.into();

        let post_order =
            PostOrderOrchestrationService::new(self.db.clone(), self.event_bus.clone())
                .with_payment_provider_registry(self.payment_provider_registry.clone());

        match order_change.change_type.as_str() {
            "exchange" => {
                post_order
                    .apply_exchange_order_change(
                        tenant_id,
                        actor_id,
                        order_change.order_id,
                        change_id,
                        idempotency_key.clone(),
                        difference_refund,
                        metadata,
                    )
                    .await
            }
            "claim" => {
                post_order
                    .apply_claim_order_change(
                        tenant_id,
                        actor_id,
                        change_id,
                        idempotency_key,
                        metadata,
                    )
                    .await
            }
            _ => {
                let order_change = order_service
                    .apply_order_change(
                        tenant_id,
                        actor_id,
                        change_id,
                        idempotency_key,
                        ApplyOrderChangeInput { metadata },
                    )
                    .await?;
                Ok(ApplyOrderChangeResult {
                    order_change,
                    refund: None,
                })
            }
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

        if order_change.id != change_id
            || order_change.tenant_id != tenant_id
            || order_change.order_id.is_nil()
        {
            return Err(OrderChangeOrchestrationError::OrderRead(
                PortError::invariant_violation(
                    "order.order_change_projection_unverified",
                    "Order did not confirm the requested change",
                ),
            ));
        }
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
                let order_id = order_change.order_id;
                let effect_fingerprint = self
                    .bind_refund_to_order_receipt
                    .then(|| exchange_refund_fingerprint(difference_refund.as_ref()));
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
                if order_change.id != change_id
                    || order_change.tenant_id != tenant_id
                    || order_change.order_id != order_id
                    || order_change.change_type != "exchange"
                    || order_change.status != "applied"
                {
                    return Err(OrderChangeOrchestrationError::OrderCommand(
                        PortError::invariant_violation(
                            "order.exchange_apply_result_unverified",
                            "Order did not confirm the applied exchange",
                        ),
                    ));
                }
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
        change: &rustok_order::OrderChangeResponse,
        difference_refund: Option<ExchangeDifferenceRefundInput>,
        can_refund: bool,
    ) -> OrderChangeOrchestrationResult<Option<rustok_payment::RefundResponse>> {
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
