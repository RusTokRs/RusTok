use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use rustok_api::{
    AuthContext, Permission, PortActor, PortContext, PortError, PortErrorKind, RequestContext,
    TenantContext,
};
use rustok_order_ports::{
    CancelOrderChangeRequest as OwnerCancelOrderChangeRequest,
    CancelOrderReturnRequest as OwnerCancelOrderReturnRequest,
    CreateOrderChangeRequest as OwnerCreateOrderChangeRequest,
    CreateOrderReturnRequest as OwnerCreateOrderReturnRequest,
};
use rustok_web::{HttpError, HttpResult};
use uuid::Uuid;

use super::super::{CommerceHttpRuntime, common::ensure_permissions};
use crate::dto::{
    CancelOrderChangeInput, CancelOrderReturnInput, CreateOrderChangeInput, CreateOrderReturnInput,
    OrderChangeResponse, OrderReturnResponse,
};

const ADMIN_POST_ORDER_OWNER: &str = "rustok_order.post_order_command";
const ADMIN_POST_ORDER_BOUNDARY: &str = "commerce_admin_post_order_command_http";

/// Record that a post-order command route was entered, describing shape instead of identity.
///
/// The request span already carries tenant and actor identity; a boundary line repeats only whether
/// they are non-nil, which resource kind the route addresses, and whether that id is non-nil.
fn log_admin_post_order_command_entry(
    operation: &'static str,
    tenant_id: Uuid,
    actor_id: Uuid,
    resource_kind: &'static str,
    resource_id: Uuid,
) {
    tracing::debug!(
        boundary = ADMIN_POST_ORDER_BOUNDARY,
        operation,
        resource_kind,
        tenant_id_non_nil = !tenant_id.is_nil(),
        actor_id_non_nil = !actor_id.is_nil(),
        resource_id_non_nil = !resource_id.is_nil(),
        "commerce admin post-order command entered with bounded diagnostics"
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

fn admin_post_order_command_context(
    tenant: &TenantContext,
    auth: &AuthContext,
    request_context: &RequestContext,
    resource_id: Uuid,
    operation: &'static str,
    idempotency_key: String,
) -> PortContext {
    let context = PortContext::new(
        tenant.id.to_string(),
        PortActor::user(auth.user_id.to_string()),
        request_context.locale.as_str(),
        format!("commerce-admin-post-order:{operation}:{resource_id}"),
    )
    .with_idempotency_key(idempotency_key)
    .with_deadline(std::time::Duration::from_secs(2));
    match request_context.channel_slug.as_deref() {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

fn map_admin_post_order_port_error(
    tenant_id: Uuid,
    actor_id: Uuid,
    resource_id: Uuid,
    operation: &'static str,
    context: &PortContext,
    error: PortError,
) -> HttpError {
    let (status, code, message, error_kind) = match &error.kind {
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
    };

    tracing::error!(
        owner = ADMIN_POST_ORDER_OWNER,
        operation,
        correlation_id = %context.correlation_id,
        tenant_id_non_nil = !tenant_id.is_nil(),
        actor_id_non_nil = !actor_id.is_nil(),
        resource_id_non_nil = !resource_id.is_nil(),
        owner_error_kind = ?error.kind,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        error_kind,
        public_code = code,
        status = %status,
        boundary = ADMIN_POST_ORDER_BOUNDARY,
        "commerce admin post-order owner command failed"
    );

    HttpError::new(status, code, message).with_retryable(error.retryable)
}

#[utoipa::path(
    post,
    path = "/admin/orders/{id}/changes",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Order ID")),
    request_body = CreateOrderChangeInput,
    responses(
        (status = 201, description = "Order change created", body = OrderChangeResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Order not found")
    )
)]
pub async fn create_order_change(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<CreateOrderChangeInput>,
) -> HttpResult<(StatusCode, Json<OrderChangeResponse>)> {
    ensure_permissions(
        &auth,
        &[Permission::ORDERS_UPDATE],
        "Permission denied: orders:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_order_id",
            "Order ID must not be nil",
        ));
    }
    log_admin_post_order_command_entry("create_order_change", tenant.id, auth.user_id, "order", id);

    let idempotency_key = require_idempotency_key(&headers)?;
    let context = admin_post_order_command_context(
        &tenant,
        &auth,
        &request_context,
        id,
        "create_change",
        idempotency_key,
    );
    let created = runtime
        .order_post_order_command_port()
        .create_change(
            context.clone(),
            OwnerCreateOrderChangeRequest {
                order_id: id,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_admin_post_order_port_error(
                tenant.id,
                auth.user_id,
                id,
                "create_change",
                &context,
                error,
            )
        })?;

    Ok((StatusCode::CREATED, Json(created)))
}

#[utoipa::path(
    post,
    path = "/admin/order-changes/{id}/cancel",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Order change ID")),
    request_body = CancelOrderChangeInput,
    responses(
        (status = 200, description = "Order change cancelled", body = OrderChangeResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Order change not found")
    )
)]
pub async fn cancel_order_change(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<CancelOrderChangeInput>,
) -> HttpResult<Json<OrderChangeResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::ORDERS_UPDATE],
        "Permission denied: orders:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_order_change_id",
            "Order change ID must not be nil",
        ));
    }
    log_admin_post_order_command_entry(
        "cancel_order_change",
        tenant.id,
        auth.user_id,
        "order_change",
        id,
    );

    let idempotency_key = require_idempotency_key(&headers)?;
    let context = admin_post_order_command_context(
        &tenant,
        &auth,
        &request_context,
        id,
        "cancel_change",
        idempotency_key,
    );
    let item = runtime
        .order_post_order_command_port()
        .cancel_change(
            context.clone(),
            OwnerCancelOrderChangeRequest {
                change_id: id,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_admin_post_order_port_error(
                tenant.id,
                auth.user_id,
                id,
                "cancel_change",
                &context,
                error,
            )
        })?;

    crate::validate_order_change_cancel_result(tenant.id, id, &item).map_err(|error| {
        map_admin_post_order_port_error(
            tenant.id,
            auth.user_id,
            id,
            "cancel_change",
            &context,
            error,
        )
    })?;
    Ok(Json(item))
}

#[utoipa::path(
    post,
    path = "/admin/orders/{id}/returns",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Order ID")),
    request_body = CreateOrderReturnInput,
    responses(
        (status = 201, description = "Return created", body = OrderReturnResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Order not found")
    )
)]
pub async fn create_order_return(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<CreateOrderReturnInput>,
) -> HttpResult<(StatusCode, Json<OrderReturnResponse>)> {
    ensure_permissions(
        &auth,
        &[Permission::ORDERS_UPDATE],
        "Permission denied: orders:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_order_id",
            "Order ID must not be nil",
        ));
    }
    log_admin_post_order_command_entry("create_order_return", tenant.id, auth.user_id, "order", id);

    let idempotency_key = require_idempotency_key(&headers)?;
    let context = admin_post_order_command_context(
        &tenant,
        &auth,
        &request_context,
        id,
        "create_return",
        idempotency_key,
    );
    let created = runtime
        .order_post_order_command_port()
        .create_return(
            context.clone(),
            OwnerCreateOrderReturnRequest {
                order_id: id,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_admin_post_order_port_error(
                tenant.id,
                auth.user_id,
                id,
                "create_return",
                &context,
                error,
            )
        })?;

    Ok((StatusCode::CREATED, Json(created)))
}

#[utoipa::path(
    post,
    path = "/admin/returns/{id}/cancel",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Return ID")),
    request_body = CancelOrderReturnInput,
    responses(
        (status = 200, description = "Return cancelled", body = OrderReturnResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Return not found")
    )
)]
pub async fn cancel_order_return(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<CancelOrderReturnInput>,
) -> HttpResult<Json<OrderReturnResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::ORDERS_UPDATE],
        "Permission denied: orders:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_order_return_id",
            "Order return ID must not be nil",
        ));
    }
    log_admin_post_order_command_entry(
        "cancel_order_return",
        tenant.id,
        auth.user_id,
        "order_return",
        id,
    );

    let idempotency_key = require_idempotency_key(&headers)?;
    let context = admin_post_order_command_context(
        &tenant,
        &auth,
        &request_context,
        id,
        "cancel_return",
        idempotency_key,
    );
    let item = runtime
        .order_post_order_command_port()
        .cancel_return(
            context.clone(),
            OwnerCancelOrderReturnRequest {
                return_id: id,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_admin_post_order_port_error(
                tenant.id,
                auth.user_id,
                id,
                "cancel_return",
                &context,
                error,
            )
        })?;

    Ok(Json(item))
}
