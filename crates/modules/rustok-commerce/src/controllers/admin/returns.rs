use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use rustok_api::{
    AuthContext, Permission, PortActor, PortContext, PortError, PortErrorKind, RequestContext,
    TenantContext,
};
use rustok_order::error::OrderError;
use rustok_payment::error::PaymentError;
use rustok_web::{HttpError, HttpResult};
use uuid::Uuid;

use super::{
    super::{CommerceHttpRuntime, common::ensure_permissions},
    AdminCompleteOrderReturnInput, AdminErrorPolicy, order_error_policy, payment_error_policy,
    reserved_refund_error_policy,
};
use crate::{
    CompleteReturnClaimInput, CompleteReturnExchangeInput, CompleteReturnRefundInput,
    CompleteReturnResolutionInput, CreateReturnDecisionInput, PaymentOrchestrationError,
    PostOrderOrchestrationError, ReturnDecisionOwnerOrchestrationError,
    ReturnDecisionOwnerOrchestrationService, ReturnDecisionResponse, dto::OrderReturnResponse,
};

const ADMIN_ORDER_RETURN_ORCHESTRATION_OWNER: &str =
    "rustok_commerce.admin_order_return_orchestration";
const ADMIN_ORDER_RETURN_BOUNDARY: &str = "commerce_admin_order_return_http";

/// Admin HTTP policy shape shared with the other admin mappers in `super`.
type AdminOrderReturnHttpPolicy = AdminErrorPolicy;

struct AdminOrderReturnOrchestrationErrorContext {
    tenant_id: Uuid,
    actor_id: Uuid,
    order_id: Option<Uuid>,
    return_id: Option<Uuid>,
    refund_id: Option<Uuid>,
    operation: &'static str,
}

impl AdminOrderReturnOrchestrationErrorContext {
    fn new(
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Option<Uuid>,
        return_id: Option<Uuid>,
        operation: &'static str,
    ) -> Self {
        Self {
            tenant_id,
            actor_id,
            order_id,
            return_id,
            refund_id: None,
            operation,
        }
    }
}

/// Record that an order-return route was entered, with bounded facts only.
///
/// `input.decision.action` is caller-supplied text, so the entry line records its length and
/// whether the decision moves money instead of the text itself.
fn log_admin_order_return_entry(
    operation: &'static str,
    tenant_id: Uuid,
    actor_id: Uuid,
    resource_kind: &'static str,
    resource_id: Uuid,
    decision_action_length: usize,
    decision_moves_money: bool,
) {
    tracing::debug!(
        boundary = ADMIN_ORDER_RETURN_BOUNDARY,
        operation,
        resource_kind,
        tenant_id_non_nil = !tenant_id.is_nil(),
        actor_id_non_nil = !actor_id.is_nil(),
        resource_id_non_nil = !resource_id.is_nil(),
        decision_action_length,
        decision_moves_money,
        "commerce admin order return entered with bounded diagnostics"
    );
}

fn require_idempotency_key(headers: &HeaderMap) -> Result<String, HttpError> {
    let value = headers
        .get("Idempotency-Key")
        .ok_or_else(|| {
            HttpError::new(
                StatusCode::BAD_REQUEST,
                "commerce_admin_idempotency_key_required",
                "Idempotency-Key header is required for this write operation",
            )
        })?
        .to_str()
        .map_err(|_| {
            HttpError::new(
                StatusCode::BAD_REQUEST,
                "commerce_admin_idempotency_key_invalid",
                "Idempotency-Key header is invalid",
            )
        })?
        .trim()
        .to_string();

    if value.is_empty() || value.len() > 191 {
        return Err(HttpError::new(
            StatusCode::BAD_REQUEST,
            "commerce_admin_idempotency_key_invalid",
            "Idempotency-Key header must contain 1 to 191 bytes",
        ));
    }

    Ok(value)
}

fn admin_return_decision_order_context(
    tenant: &TenantContext,
    auth: &AuthContext,
    request_context: &RequestContext,
    order_id: Uuid,
    idempotency_key: String,
) -> PortContext {
    let mut context = PortContext::new(
        tenant.id.to_string(),
        PortActor::user(auth.user_id.to_string()),
        request_context.locale.as_str(),
        format!("commerce-admin-return-decision:{order_id}"),
    )
    .with_idempotency_key(idempotency_key)
    .with_deadline(std::time::Duration::from_secs(2));

    if let Some(channel) = request_context.channel_slug.as_deref() {
        context = context.with_channel(channel);
    }

    context
}

fn optional_uuid_shape(value: Option<Uuid>) -> &'static str {
    match value {
        None => "absent",
        Some(value) if value.is_nil() => "present_nil",
        Some(_) => "present_non_nil",
    }
}

fn admin_order_port_error_policy(error: &PortError) -> AdminOrderReturnHttpPolicy {
    match &error.kind {
        PortErrorKind::Validation => (
            StatusCode::BAD_REQUEST,
            "commerce_admin_order_invalid",
            "Order request is invalid",
            "validation",
        ),
        PortErrorKind::NotFound => (
            StatusCode::NOT_FOUND,
            "commerce_admin_not_found",
            "Commerce resource not found",
            "not_found",
        ),
        PortErrorKind::Conflict => (
            StatusCode::CONFLICT,
            "commerce_admin_order_state_conflict",
            "Order operation conflicts with the current state",
            "state_conflict",
        ),
        PortErrorKind::Forbidden => (
            StatusCode::FORBIDDEN,
            "commerce_permission_denied",
            "Permission denied",
            "forbidden",
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_order_storage_unavailable",
            "Order storage is temporarily unavailable",
            "temporarily_unavailable",
        ),
        PortErrorKind::InvariantViolation => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "commerce_admin_order_failed",
            "Order operation could not be completed safely",
            "invariant_violation",
        ),
    }
}

fn admin_payment_port_error_policy(error: &PortError) -> AdminOrderReturnHttpPolicy {
    match &error.kind {
        PortErrorKind::Validation => (
            StatusCode::BAD_REQUEST,
            "commerce_admin_payment_invalid",
            "Payment request is invalid",
            "validation",
        ),
        PortErrorKind::NotFound => (
            StatusCode::NOT_FOUND,
            "commerce_admin_not_found",
            "Commerce resource not found",
            "not_found",
        ),
        PortErrorKind::Conflict => (
            StatusCode::CONFLICT,
            "commerce_admin_payment_state_conflict",
            "Payment operation conflicts with the current state",
            "state_conflict",
        ),
        PortErrorKind::Forbidden => (
            StatusCode::FORBIDDEN,
            "commerce_permission_denied",
            "Permission denied",
            "forbidden",
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_payment_storage_unavailable",
            "Payment storage is temporarily unavailable",
            "temporarily_unavailable",
        ),
        PortErrorKind::InvariantViolation => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "commerce_admin_payment_failed",
            "Payment state could not be read safely",
            "invariant_violation",
        ),
    }
}

fn map_admin_return_decision_order_port_error(
    tenant_id: Uuid,
    actor_id: Uuid,
    order_id: Uuid,
    context: &PortContext,
    error: PortError,
) -> HttpError {
    let (status, code, message, error_kind) = admin_order_port_error_policy(&error);
    tracing::error!(
        owner = "rustok_order.post_order_command",
        consumer_operation = "create_return_decision",
        correlation_id = %context.correlation_id,
        tenant_id_non_nil = !tenant_id.is_nil(),
        actor_id_non_nil = !actor_id.is_nil(),
        order_id_non_nil = !order_id.is_nil(),
        owner_error_kind = ?error.kind,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        error_kind,
        public_code = code,
        status = %status,
        boundary = ADMIN_ORDER_RETURN_BOUNDARY,
        "commerce admin return-decision Order owner command failed with bounded diagnostics"
    );
    HttpError::new(status, code, message).with_retryable(error.retryable)
}

fn map_admin_return_decision_payment_port_error(
    tenant_id: Uuid,
    actor_id: Uuid,
    order_id: Uuid,
    context: &PortContext,
    error: PortError,
) -> HttpError {
    let (status, code, message, error_kind) = admin_payment_port_error_policy(&error);
    tracing::error!(
        owner = "rustok_payment.admin_read",
        owner_operation = "list_payment_collection_projections",
        consumer_operation = "create_return_decision",
        correlation_id = %context.correlation_id,
        tenant_id_non_nil = !tenant_id.is_nil(),
        actor_id_non_nil = !actor_id.is_nil(),
        order_id_non_nil = !order_id.is_nil(),
        owner_error_kind = ?error.kind,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        error_kind,
        public_code = code,
        status = %status,
        boundary = ADMIN_ORDER_RETURN_BOUNDARY,
        "commerce admin return-decision Payment owner read failed with bounded diagnostics"
    );
    HttpError::new(status, code, message).with_retryable(error.retryable)
}

fn admin_owner_port_policy(owner: &str, error: &PortError) -> AdminOrderReturnHttpPolicy {
    match owner {
        "rustok_payment" => admin_payment_port_error_policy(error),
        _ => admin_order_port_error_policy(error),
    }
}

fn map_admin_order_return_orchestration_error(
    mut context: AdminOrderReturnOrchestrationErrorContext,
    error: PostOrderOrchestrationError,
) -> HttpError {
    let (status, code, message, error_kind, source_owner) = match &error {
        PostOrderOrchestrationError::Order(source) => {
            match source {
                OrderError::OrderNotFound(id) => context.order_id = Some(*id),
                OrderError::OrderReturnNotFound(id) => context.return_id = Some(*id),
                _ => {}
            }
            let (status, code, message, error_kind) = order_error_policy(source);
            (status, code, message, error_kind, "rustok_order")
        }
        PostOrderOrchestrationError::Payment(source) => {
            if let PaymentError::RefundNotFound(id) = source {
                context.refund_id = Some(*id);
            }
            let (status, code, message, error_kind) = payment_error_policy(source);
            (status, code, message, error_kind, "rustok_payment")
        }
        PostOrderOrchestrationError::PaymentOrchestration(source) => match source {
            PaymentOrchestrationError::Provider(source)
            | PaymentOrchestrationError::Payment(source) => {
                if let PaymentError::RefundNotFound(id) = source {
                    context.refund_id = Some(*id);
                }
                let (status, code, message, error_kind) = payment_error_policy(source);
                (status, code, message, error_kind, "rustok_payment")
            }
            PaymentOrchestrationError::ProviderAfterRefundReservation { refund_id, source } => {
                context.refund_id = Some(*refund_id);
                let (status, code, message, error_kind) = reserved_refund_error_policy(source);
                (status, code, message, error_kind, "rustok_payment")
            }
        },
        PostOrderOrchestrationError::OwnerPort { owner, error } => {
            let (status, code, message, error_kind) = admin_owner_port_policy(owner, error);
            (status, code, message, error_kind, *owner)
        }
        PostOrderOrchestrationError::Validation(_) => (
            StatusCode::BAD_REQUEST,
            "commerce_admin_post_order_invalid",
            "Post-order request is invalid",
            "validation",
            "rustok_commerce",
        ),
    };
    let tenant_id_non_nil = !context.tenant_id.is_nil();
    let actor_id_non_nil = !context.actor_id.is_nil();
    let order_id_shape = optional_uuid_shape(context.order_id);
    let return_id_shape = optional_uuid_shape(context.return_id);
    let refund_id_shape = optional_uuid_shape(context.refund_id);
    tracing::error!(
        owner = ADMIN_ORDER_RETURN_ORCHESTRATION_OWNER,
        source_owner,
        tenant_id_non_nil,
        actor_id_non_nil,
        order_id_shape,
        return_id_shape,
        refund_id_shape,
        operation = context.operation,
        error_kind,
        public_code = code,
        status = %status,
        boundary = ADMIN_ORDER_RETURN_BOUNDARY,
        "commerce admin order return orchestration failed with bounded diagnostics"
    );
    HttpError::new(status, code, message)
}

#[utoipa::path(
    post,
    path = "/admin/orders/{id}/returns/decision",
    tag = "admin",
    params(
        ("id" = Uuid, Path, description = "Order ID"),
        ("Idempotency-Key" = String, Header, description = "Caller-owned idempotency key")
    ),
    request_body = CreateReturnDecisionInput,
    responses(
        (status = 201, description = "Return decision created", body = ReturnDecisionResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Order not found")
    )
)]
pub async fn create_order_return_decision(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<CreateReturnDecisionInput>,
) -> HttpResult<(StatusCode, Json<ReturnDecisionResponse>)> {
    ensure_permissions(
        &auth,
        &[Permission::ORDERS_UPDATE],
        "Permission denied: orders:update required",
    )?;
    let decision_moves_money = super::decision_requires_payments_update(
        input.decision.action.as_str(),
        input.decision.refund.is_some(),
    );
    if decision_moves_money {
        ensure_permissions(
            &auth,
            &[Permission::PAYMENTS_UPDATE],
            "Permission denied: payments:update required",
        )?;
    }
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_tenant",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_id",
            "Order ID must not be nil",
        ));
    }
    log_admin_order_return_entry(
        "create_order_return_decision",
        tenant.id,
        auth.user_id,
        "order",
        id,
        input.decision.action.chars().count(),
        decision_moves_money,
    );

    let idempotency_key = require_idempotency_key(&headers)?;
    let context =
        admin_return_decision_order_context(&tenant, &auth, &request_context, id, idempotency_key);
    let service = ReturnDecisionOwnerOrchestrationService::new(
        runtime.order_post_order_command_port(),
        runtime.payment_admin_read_port(),
        runtime.payment_admin_refund_command_port(),
        runtime.fulfillment_read_port(),
    )
    .with_order_read_port(runtime.order_read_port());
    let decision = service
        .create_return_decision(context.clone(), tenant.id, id, input)
        .await
        .map_err(|error| match error {
            ReturnDecisionOwnerOrchestrationError::OrderCommand(error) => {
                map_admin_return_decision_order_port_error(
                    tenant.id,
                    auth.user_id,
                    id,
                    &context,
                    error,
                )
            }
            ReturnDecisionOwnerOrchestrationError::PaymentRead(error) => {
                map_admin_return_decision_payment_port_error(
                    tenant.id,
                    auth.user_id,
                    id,
                    &context,
                    error,
                )
            }
            ReturnDecisionOwnerOrchestrationError::PaymentCommand { collection_id, error } => {
                super::payments::map_payment_command_error(
                    tenant.id,
                    auth.user_id,
                    collection_id,
                    "create_return_refund",
                    &context,
                    error,
                )
            }
            ReturnDecisionOwnerOrchestrationError::PostOrder(error) => {
                map_admin_order_return_orchestration_error(
                    AdminOrderReturnOrchestrationErrorContext::new(
                        tenant.id,
                        auth.user_id,
                        Some(id),
                        None,
                        "create_return_decision",
                    ),
                    error,
                )
            }
        })?;
    Ok((StatusCode::CREATED, Json(decision)))
}

#[utoipa::path(
    post,
    path = "/admin/returns/{id}/complete",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Return ID")),
    request_body = AdminCompleteOrderReturnInput,
    responses(
        (status = 200, description = "Return completed", body = OrderReturnResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Return not found")
    )
)]
pub async fn complete_order_return(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<AdminCompleteOrderReturnInput>,
) -> HttpResult<Json<OrderReturnResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::ORDERS_UPDATE],
        "Permission denied: orders:update required",
    )?;
    let refund_present = input.refund.is_some();
    if refund_present {
        ensure_permissions(
            &auth,
            &[Permission::PAYMENTS_UPDATE],
            "Permission denied: payments:update required",
        )?;
    }
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_tenant",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_id",
            "Return ID must not be nil",
        ));
    }
    log_admin_order_return_entry(
        "complete_order_return",
        tenant.id,
        auth.user_id,
        "order_return",
        id,
        0,
        refund_present,
    );

    let command = CompleteReturnResolutionInput {
        resolution_type: input.resolution_type,
        refund_id: input.refund_id,
        order_change_id: input.order_change_id,
        refund: input.refund.map(|refund| CompleteReturnRefundInput {
            payment_collection_id: refund.payment_collection_id,
            amount: refund.amount,
            reason: refund.reason,
            metadata: refund.metadata,
            complete: refund.complete,
        }),
        exchange: input.exchange.map(|exchange| CompleteReturnExchangeInput {
            description: exchange.description,
            preview: exchange.preview,
            metadata: exchange.metadata,
        }),
        claim: input.claim.map(|claim| CompleteReturnClaimInput {
            description: claim.description,
            preview: claim.preview,
            metadata: claim.metadata,
        }),
        metadata: input.metadata,
    };
    let item = runtime
        .return_completion_orchestration()
        .complete_return(tenant.id, auth.user_id, id, command)
        .await
        .map_err(|error| {
            map_admin_order_return_orchestration_error(
                AdminOrderReturnOrchestrationErrorContext::new(
                    tenant.id,
                    auth.user_id,
                    None,
                    Some(id),
                    "complete_return",
                ),
                error,
            )
        })?;

    Ok(Json(item))
}
