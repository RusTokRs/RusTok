use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_core::events::TransactionalEventBus;
use rustok_order_ports::{
    CheckoutOrderIdentityPort, CheckoutOrderLifecycleBinding, CheckoutOrderLifecyclePort,
    CheckoutOrderProjectionReadPort, ConfirmCheckoutOrderRequest,
    CreatePendingCheckoutOrderRequest, CreatedCheckoutOrder, OrderResponse, OrderStatusKind,
    ReadCheckoutOrderIdentityByOperationRequest, checkout_order_request_hash,
    validate_checkout_order_confirmation_response, validate_checkout_order_creation_response,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{CreateCheckoutOrderIdentityInput, OrderError, OrderService, OrderServiceRuntime};

struct InProcessCheckoutOrderLifecyclePort {
    service: OrderService,
    identity: Arc<dyn CheckoutOrderIdentityPort>,
    projection: Arc<dyn CheckoutOrderProjectionReadPort>,
}

pub fn in_process_checkout_order_lifecycle_binding(
    db: DatabaseConnection,
    events: TransactionalEventBus,
    runtime: Option<OrderServiceRuntime>,
) -> CheckoutOrderLifecycleBinding {
    let identity = crate::in_process_checkout_order_identity_port(db.clone());
    let projection = crate::in_process_checkout_order_projection_read_port(
        db.clone(),
        events.clone(),
        runtime.clone(),
    );
    let commands = Arc::new(InProcessCheckoutOrderLifecyclePort {
        service: OrderService::new(db, events).with_native_runtime(runtime),
        identity: identity.clone(),
        projection,
    });
    CheckoutOrderLifecycleBinding::new(identity, commands)
}

fn admit(
    context: &PortContext,
    checkout_operation_id: Uuid,
    cart_id: Uuid,
) -> Result<(Uuid, Uuid), PortError> {
    context.require_policy(PortCallPolicy::write())?;
    context.require_write_semantics()?;
    let tenant = Uuid::parse_str(&context.tenant_id).map_err(|_| {
        PortError::validation(
            "checkout.order_request_invalid",
            "checkout Order tenant is invalid",
        )
    })?;
    let actor = Uuid::parse_str(&context.actor.id).map_err(|_| {
        PortError::validation(
            "checkout.order_request_invalid",
            "checkout Order actor is invalid",
        )
    })?;
    if tenant.is_nil()
        || checkout_operation_id.is_nil()
        || cart_id.is_nil()
        || context
            .causation_id
            .as_deref()
            .and_then(|id| Uuid::parse_str(id).ok())
            != Some(checkout_operation_id)
    {
        return Err(PortError::validation(
            "checkout.order_request_invalid",
            "checkout Order operation context is invalid",
        ));
    }
    // Nil actor is the existing admitted guest checkout convention.
    Ok((tenant, actor))
}

fn owner_error(context: &PortContext, operation: &'static str, error: OrderError) -> PortError {
    let (kind, code, message, retryable) = match error {
        OrderError::Validation(_) => (
            PortErrorKind::Validation,
            "checkout.order_request_invalid",
            "Checkout order request is invalid",
            false,
        ),
        OrderError::OrderNotFound(_)
        | OrderError::OrderReturnNotFound(_)
        | OrderError::OrderChangeNotFound(_) => (
            PortErrorKind::NotFound,
            "checkout.order_resource_not_found",
            "Checkout order resource was not found",
            false,
        ),
        OrderError::InvalidTransition { .. } | OrderError::IdempotencyConflict => (
            PortErrorKind::Conflict,
            "checkout.order_state_conflict",
            "Checkout order state conflicts with the requested operation",
            false,
        ),
        OrderError::Database(_) => (
            PortErrorKind::Unavailable,
            "checkout.order_temporarily_unavailable",
            "Checkout order service is temporarily unavailable",
            true,
        ),
        OrderError::CommandReceiptCorrupt => (
            PortErrorKind::InvariantViolation,
            "checkout.order_receipt_corrupt",
            "Checkout order operation could not be completed safely",
            false,
        ),
        OrderError::Core(_) => (
            PortErrorKind::InvariantViolation,
            "checkout.order_operation_failed",
            "Checkout order operation could not be completed safely",
            false,
        ),
    };
    tracing::debug!(
        owner = "rustok_order.checkout_lifecycle",
        operation,
        correlation_id = %context.correlation_id,
        tenant_id_length = context.tenant_id.chars().count(),
        actor_id_length = context.actor.id.chars().count(),
        deadline_ms = ?context.deadline_ms,
        code,
        retryable,
        "checkout Order lifecycle command rejected"
    );
    PortError::new(kind, code, message, retryable)
}

impl InProcessCheckoutOrderLifecyclePort {
    async fn observe_pending(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        request: &CreatePendingCheckoutOrderRequest,
    ) -> Result<Option<CreatedCheckoutOrder>, PortError> {
        let Some(identity) = self
            .identity
            .read_by_operation(
                context.clone(),
                ReadCheckoutOrderIdentityByOperationRequest {
                    checkout_operation_id: request.checkout_operation_id,
                },
            )
            .await?
        else {
            return Ok(None);
        };
        if identity.tenant_id != tenant_id
            || identity.checkout_operation_id != request.checkout_operation_id
            || identity.source_cart_id != Some(request.cart_id)
            || identity.snapshot_hash.as_deref() != Some(request.snapshot_hash.as_str())
            || identity.request_hash.as_deref() != Some(request.request_hash.as_str())
            || identity.order_id.is_nil()
        {
            return Err(PortError::conflict(
                "order.checkout_request_conflict",
                "checkout Order is already bound to different request evidence",
            ));
        }
        let order = self
            .projection
            .read_checkout_order(
                context.clone(),
                rustok_order_ports::ReadCheckoutOrderProjectionRequest {
                    checkout_operation_id: request.checkout_operation_id,
                    expected_order_id: identity.order_id,
                    expected_cart_id: request.cart_id,
                    locale: None,
                    fallback_locale: None,
                },
            )
            .await?;
        let created = CreatedCheckoutOrder { order, identity };
        validate_checkout_order_creation_response(tenant_id, request, &created)?;
        Ok(Some(created))
    }
}

#[async_trait]
impl CheckoutOrderLifecyclePort for InProcessCheckoutOrderLifecyclePort {
    async fn create_pending_checkout_order(
        &self,
        context: PortContext,
        request: CreatePendingCheckoutOrderRequest,
    ) -> Result<CreatedCheckoutOrder, PortError> {
        let (tenant_id, actor_id) =
            admit(&context, request.checkout_operation_id, request.cart_id)?;
        let checkout = request
            .input
            .metadata
            .get("checkout")
            .and_then(serde_json::Value::as_object);
        let metadata_op = checkout
            .and_then(|value| value.get("operation_id"))
            .and_then(serde_json::Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok());
        let metadata_snapshot = checkout
            .and_then(|value| value.get("snapshot_hash"))
            .and_then(serde_json::Value::as_str);
        let metadata_request = checkout
            .and_then(|value| value.get("order_request_hash"))
            .and_then(serde_json::Value::as_str);
        if metadata_op != Some(request.checkout_operation_id)
            || metadata_snapshot != Some(request.snapshot_hash.as_str())
            || metadata_request != Some(request.request_hash.as_str())
            || request.snapshot_hash.trim().is_empty()
            || checkout_order_request_hash(
                &request.input,
                request.channel_id,
                request.channel_slug.as_deref(),
            )? != request.request_hash
        {
            return Err(PortError::validation(
                "checkout.order_request_invalid",
                "checkout Order request identity evidence is invalid",
            ));
        }
        if let Some(existing) = self.observe_pending(&context, tenant_id, &request).await? {
            return Ok(existing);
        }
        let created = self
            .service
            .create_checkout_order_with_channel(
                tenant_id,
                actor_id,
                request.input.clone(),
                request.channel_id,
                request.channel_slug.clone(),
                CreateCheckoutOrderIdentityInput {
                    checkout_operation_id: request.checkout_operation_id,
                    source_cart_id: request.cart_id,
                    payment_collection_id: None,
                    shipping_option_id: None,
                    snapshot_hash: request.snapshot_hash.clone(),
                    request_hash: request.request_hash.clone(),
                },
            )
            .await;
        match created {
            Ok(order) => {
                let identity = self
                    .identity
                    .read_by_operation(
                        context.clone(),
                        ReadCheckoutOrderIdentityByOperationRequest {
                            checkout_operation_id: request.checkout_operation_id,
                        },
                    )
                    .await?
                    .ok_or_else(|| {
                        PortError::invariant_violation(
                            "order.checkout_creation_identity_missing",
                            "checkout Order creation identity is missing",
                        )
                    })?;
                let created = CreatedCheckoutOrder { order, identity };
                validate_checkout_order_creation_response(tenant_id, &request, &created)?;
                Ok(created)
            }
            Err(error) => {
                if let Some(existing) = self.observe_pending(&context, tenant_id, &request).await? {
                    return Ok(existing);
                }
                Err(owner_error(&context, "create_checkout_order", error))
            }
        }
    }

    async fn confirm_checkout_order(
        &self,
        context: PortContext,
        request: ConfirmCheckoutOrderRequest,
    ) -> Result<OrderResponse, PortError> {
        let (tenant_id, actor_id) = admit(
            &context,
            request.projection.checkout_operation_id,
            request.projection.expected_cart_id,
        )?;
        let order = self
            .projection
            .read_checkout_order(context.clone(), request.projection.clone())
            .await?;
        let confirmed = match order.status_kind() {
            OrderStatusKind::Pending => self
                .service
                .confirm_order(tenant_id, actor_id, order.id)
                .await
                .map_err(|error| owner_error(&context, "confirm_order", error))?,
            OrderStatusKind::Confirmed => order,
            _ => {
                return Err(PortError::conflict(
                    "checkout.order_state_conflict",
                    "Checkout order state conflicts with the requested operation",
                ));
            }
        };
        validate_checkout_order_confirmation_response(tenant_id, &request, &confirmed)?;
        Ok(confirmed)
    }
}
