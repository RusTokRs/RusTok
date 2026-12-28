use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use rustok_api::{PortActor, PortContext, PortError, PortErrorKind, RequestContext, TenantContext};
use rustok_customer_ports::CustomerResponse;
use rustok_order_ports::{
    CreateOrderReturnRequest, ListOrderChangeProjectionsRequest, ListOrderReturnProjectionsRequest,
    ReadOrderProjectionRequest,
};
use rustok_payment_ports::ListRefundsByOrderRequest;
use rustok_web::{HttpError, HttpResult};
use uuid::Uuid;

use super::{
    super::{
        CommerceHttpRuntime,
        common::{PaginatedResponse, PaginationMeta, PaginationParams},
    },
    StoreOrderChangesParams, StoreOrderRefundsParams, StoreOrderReturnsParams,
};
use crate::dto::{
    CreateOrderReturnInput, OrderChangeResponse, OrderResponse, OrderReturnResponse, RefundResponse,
};

const STOREFRONT_ORDER_CUSTOMER_OWNER: &str = "rustok_customer";
const STOREFRONT_ORDER_CUSTOMER_OWNER_OPERATION: &str = "read_customer_projection_by_user";
const STOREFRONT_ORDER_CUSTOMER_BOUNDARY: &str = "commerce_storefront_order_http";
const STOREFRONT_ORDER_OWNER: &str = "rustok_order.storefront_orders";
const STOREFRONT_ORDER_DETAIL_OPERATION: &str = "read_order_projection";
const STOREFRONT_ORDER_RETURN_LIST_OPERATION: &str = "list_order_return_projections";
const STOREFRONT_ORDER_CHANGE_LIST_OPERATION: &str = "list_order_change_projections";
const STOREFRONT_ORDER_RETURN_COMMAND_OPERATION: &str = "create_return";
const STOREFRONT_ORDER_PAYMENT_OWNER: &str = "rustok_payment.storefront_order_refunds";
const STOREFRONT_ORDER_PAYMENT_BOUNDARY: &str = "commerce_storefront_order_http";

fn log_storefront_order_route_entry(
    boundary: &'static str,
    operation: &'static str,
    tenant_id: Uuid,
    actor_id: Uuid,
    order_id: Option<Uuid>,
) {
    tracing::debug!(
        boundary,
        operation,
        tenant_id_non_nil = !tenant_id.is_nil(),
        actor_id_non_nil = !actor_id.is_nil(),
        order_id_present = order_id.is_some(),
        order_id_non_nil = order_id.is_some_and(|value| !value.is_nil()),
        "storefront order route entered with bounded diagnostics"
    );
}

fn map_storefront_customer_port_error(
    error: PortError,
    context: &PortContext,
    user_id: Uuid,
    consumer_operation: &'static str,
) -> HttpError {
    let owner_error_kind = match &error.kind {
        PortErrorKind::Validation => "validation",
        PortErrorKind::NotFound => "not_found",
        PortErrorKind::Conflict => "conflict",
        PortErrorKind::Forbidden => "forbidden",
        PortErrorKind::Unavailable => "unavailable",
        PortErrorKind::Timeout => "timeout",
        PortErrorKind::InvariantViolation => "invariant_violation",
    };
    let owner_code_length = error.code.chars().count();
    let retryable = error.retryable;
    let public = super::storefront_customer_public_error(&error);
    let critical = matches!(
        public.status,
        StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
            | StatusCode::INTERNAL_SERVER_ERROR
    );
    if critical {
        tracing::error!(
            owner = STOREFRONT_ORDER_CUSTOMER_OWNER,
            owner_operation = STOREFRONT_ORDER_CUSTOMER_OWNER_OPERATION,
            consumer_operation,
            correlation_id = %context.correlation_id,
            tenant_id_length = context.tenant_id.chars().count(),
            actor_kind = match &context.actor.kind {
                rustok_api::PortActorKind::User => "user",
                rustok_api::PortActorKind::Service => "service",
                rustok_api::PortActorKind::System => "system",
            },
            actor_id_length = context.actor.id.chars().count(),
            user_id_non_nil = !user_id.is_nil(),
            channel_present = context.channel.is_some(),
            channel_length = context.channel.as_ref().map(|value| value.chars().count()),
            locale_length = context.locale.chars().count(),
            claim_count = context.claims.len(),
            role_count = context.roles.len(),
            causation_id_present = context.causation_id.is_some(),
            causation_id_length = ?context.causation_id.as_ref().map(|value| value.chars().count()),
            traceparent_present = context.traceparent.is_some(),
            traceparent_length = ?context.traceparent.as_ref().map(|value| value.chars().count()),
            idempotency_key_present = context.idempotency_key.is_some(),
            idempotency_key_length = ?context
                .idempotency_key
                .as_ref()
                .map(|value| value.chars().count()),
            deadline_ms_present = context.deadline_ms.is_some(),
            owner_error_kind,
            owner_code_length,
            retryable,
            public_status = %public.status,
            boundary = STOREFRONT_ORDER_CUSTOMER_BOUNDARY,
            "storefront customer read failed with bounded diagnostics"
        );
    } else {
        tracing::warn!(
            owner = STOREFRONT_ORDER_CUSTOMER_OWNER,
            owner_operation = STOREFRONT_ORDER_CUSTOMER_OWNER_OPERATION,
            consumer_operation,
            correlation_id = %context.correlation_id,
            tenant_id_length = context.tenant_id.chars().count(),
            actor_kind = match &context.actor.kind {
                rustok_api::PortActorKind::User => "user",
                rustok_api::PortActorKind::Service => "service",
                rustok_api::PortActorKind::System => "system",
            },
            actor_id_length = context.actor.id.chars().count(),
            user_id_non_nil = !user_id.is_nil(),
            channel_present = context.channel.is_some(),
            channel_length = context.channel.as_ref().map(|value| value.chars().count()),
            locale_length = context.locale.chars().count(),
            claim_count = context.claims.len(),
            role_count = context.roles.len(),
            causation_id_present = context.causation_id.is_some(),
            causation_id_length = ?context.causation_id.as_ref().map(|value| value.chars().count()),
            traceparent_present = context.traceparent.is_some(),
            traceparent_length = ?context.traceparent.as_ref().map(|value| value.chars().count()),
            idempotency_key_present = context.idempotency_key.is_some(),
            idempotency_key_length = ?context
                .idempotency_key
                .as_ref()
                .map(|value| value.chars().count()),
            deadline_ms_present = context.deadline_ms.is_some(),
            owner_error_kind,
            owner_code_length,
            retryable,
            public_status = %public.status,
            boundary = STOREFRONT_ORDER_CUSTOMER_BOUNDARY,
            "storefront customer read was rejected with bounded diagnostics"
        );
    }
    public
}

fn storefront_order_read_port_context(
    tenant_id: Uuid,
    auth: &rustok_api::AuthContext,
    request_context: &RequestContext,
    order_id: Uuid,
    operation: &'static str,
) -> PortContext {
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(auth.user_id.to_string()),
        request_context.locale.as_str(),
        format!("commerce-storefront-order:{operation}:{order_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    match request_context.channel_slug.as_deref() {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

fn require_idempotency_key(headers: &HeaderMap) -> Result<String, HttpError> {
    let value = headers
        .get("Idempotency-Key")
        .ok_or_else(|| {
            HttpError::new(
                StatusCode::BAD_REQUEST,
                "commerce_store_idempotency_key_required",
                "Idempotency-Key header is required for this write operation",
            )
        })?
        .to_str()
        .map_err(|_| {
            HttpError::new(
                StatusCode::BAD_REQUEST,
                "commerce_store_idempotency_key_invalid",
                "Idempotency-Key header is invalid",
            )
        })?
        .trim()
        .to_string();

    if value.is_empty() || value.len() > 191 {
        return Err(HttpError::new(
            StatusCode::BAD_REQUEST,
            "commerce_store_idempotency_key_invalid",
            "Idempotency-Key header must contain 1 to 191 bytes",
        ));
    }

    Ok(value)
}

fn storefront_order_return_command_context(
    tenant_id: Uuid,
    auth: &rustok_api::AuthContext,
    request_context: &RequestContext,
    order_id: Uuid,
    idempotency_key: String,
) -> PortContext {
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(auth.user_id.to_string()),
        request_context.locale.as_str(),
        format!("commerce-storefront-order:create-return:{order_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(2))
    .with_idempotency_key(idempotency_key);
    match request_context.channel_slug.as_deref() {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

fn map_storefront_order_port_error(
    error: PortError,
    context: &PortContext,
    owner_operation: &'static str,
    consumer_operation: &'static str,
    actor_id: Uuid,
    customer_id: Uuid,
    order_id: Uuid,
) -> HttpError {
    let (status, code, message, error_kind) = match &error.kind {
        PortErrorKind::Validation => (
            StatusCode::BAD_REQUEST,
            "commerce_store_order_invalid",
            "Order request is invalid",
            "validation",
        ),
        PortErrorKind::NotFound => (
            StatusCode::NOT_FOUND,
            "commerce_store_order_not_found",
            "Order resource was not found",
            "not_found",
        ),
        PortErrorKind::Conflict => (
            StatusCode::CONFLICT,
            "commerce_store_order_state_conflict",
            "Order operation conflicts with the current state",
            "state_conflict",
        ),
        PortErrorKind::Forbidden => (
            StatusCode::FORBIDDEN,
            "commerce_store_order_access_denied",
            "Order does not belong to the current customer",
            "forbidden",
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_store_order_unavailable",
            "Order service is temporarily unavailable",
            "unavailable",
        ),
        PortErrorKind::InvariantViolation => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "commerce_store_order_failed",
            "Order operation could not be completed safely",
            "invariant_violation",
        ),
    };
    tracing::error!(
        owner = STOREFRONT_ORDER_OWNER,
        owner_operation,
        consumer_operation,
        correlation_id = %context.correlation_id,
        tenant_id_length = context.tenant_id.chars().count(),
        actor_id_non_nil = !actor_id.is_nil(),
        customer_id_non_nil = !customer_id.is_nil(),
        order_id_non_nil = !order_id.is_nil(),
        actor_kind = match &context.actor.kind {
            rustok_api::PortActorKind::User => "user",
            rustok_api::PortActorKind::Service => "service",
            rustok_api::PortActorKind::System => "system",
        },
        channel_present = context.channel.is_some(),
        channel_length = context.channel.as_ref().map(|value| value.chars().count()),
        locale_length = context.locale.chars().count(),
        owner_error_kind = error_kind,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        public_status = %status,
        boundary = STOREFRONT_ORDER_CUSTOMER_BOUNDARY,
        "storefront order owner read failed with bounded diagnostics"
    );
    HttpError::new(status, code, message).with_retryable(error.retryable)
}

fn map_storefront_order_command_port_error(
    error: PortError,
    context: &PortContext,
    actor_id: Uuid,
    customer_id: Uuid,
    order_id: Uuid,
) -> HttpError {
    let (status, code, message, error_kind) = match &error.kind {
        PortErrorKind::Validation => (
            StatusCode::BAD_REQUEST,
            "commerce_store_order_invalid",
            "Order request is invalid",
            "validation",
        ),
        PortErrorKind::NotFound => (
            StatusCode::NOT_FOUND,
            "commerce_store_order_not_found",
            "Order resource was not found",
            "not_found",
        ),
        PortErrorKind::Conflict => (
            StatusCode::CONFLICT,
            "commerce_store_order_state_conflict",
            "Order operation conflicts with the current state",
            "state_conflict",
        ),
        PortErrorKind::Forbidden => (
            StatusCode::FORBIDDEN,
            "commerce_store_order_access_denied",
            "Order does not belong to the current customer",
            "forbidden",
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_store_order_unavailable",
            "Order service is temporarily unavailable",
            "unavailable",
        ),
        PortErrorKind::InvariantViolation => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "commerce_store_order_failed",
            "Order operation could not be completed safely",
            "invariant_violation",
        ),
    };
    tracing::error!(
        owner = "rustok_order",
        owner_operation = STOREFRONT_ORDER_RETURN_COMMAND_OPERATION,
        consumer_operation = "create_order_return",
        correlation_id = %context.correlation_id,
        tenant_id_non_nil = !context.tenant_id.is_empty(),
        actor_id_non_nil = !actor_id.is_nil(),
        customer_id_non_nil = !customer_id.is_nil(),
        order_id_non_nil = !order_id.is_nil(),
        owner_error_kind = ?error.kind,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        error_kind,
        public_code = code,
        status = %status,
        boundary = STOREFRONT_ORDER_CUSTOMER_BOUNDARY,
        "storefront Order return command failed with bounded diagnostics"
    );
    HttpError::new(status, code, message).with_retryable(error.retryable)
}

fn map_storefront_payment_port_error(
    error: PortError,
    context: &PortContext,
    actor_id: Uuid,
    customer_id: Uuid,
    order_id: Uuid,
) -> HttpError {
    let (status, code, message, error_kind) = match error.code.as_str() {
        "payment.order_refund_provider_unavailable" => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_store_payment_provider_unavailable",
            "Payment provider is temporarily unavailable",
            "provider_unavailable",
        ),
        "payment.order_refund_provider_invalid_response" => (
            StatusCode::BAD_GATEWAY,
            "commerce_store_payment_provider_invalid_response",
            "Payment provider returned an invalid response",
            "provider_invalid_response",
        ),
        "payment.order_refund_reconciliation_required" => (
            StatusCode::CONFLICT,
            "commerce_store_payment_reconciliation_required",
            "Payment state requires reconciliation",
            "reconciliation_required",
        ),
        "payment.order_refund_provider_not_configured" => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_store_payment_provider_not_configured",
            "Payment provider is not configured for this tenant",
            "provider_configuration",
        ),
        _ => match &error.kind {
            PortErrorKind::Validation => (
                StatusCode::BAD_REQUEST,
                "commerce_store_payment_invalid",
                "Payment request is invalid",
                "validation",
            ),
            PortErrorKind::NotFound => (
                StatusCode::NOT_FOUND,
                "commerce_store_payment_not_found",
                "Payment resource was not found",
                "not_found",
            ),
            PortErrorKind::Conflict => (
                StatusCode::CONFLICT,
                "commerce_store_payment_state_conflict",
                "Payment operation conflicts with the current state",
                "state_conflict",
            ),
            PortErrorKind::Unavailable | PortErrorKind::Timeout => (
                StatusCode::SERVICE_UNAVAILABLE,
                "commerce_store_payment_unavailable",
                "Payment service is temporarily unavailable",
                "unavailable",
            ),
            PortErrorKind::InvariantViolation => (
                StatusCode::BAD_GATEWAY,
                "commerce_store_payment_provider_invalid_response",
                "Payment provider returned an invalid response",
                "provider_invalid_response",
            ),
            PortErrorKind::Forbidden => (
                StatusCode::FORBIDDEN,
                "commerce_store_order_access_denied",
                "Order does not belong to the current customer",
                "forbidden",
            ),
        },
    };
    tracing::error!(
        owner = STOREFRONT_ORDER_PAYMENT_OWNER,
        owner_operation = "list_refunds_by_order",
        consumer_operation = "list_order_refunds",
        correlation_id = %context.correlation_id,
        tenant_id_non_empty = !context.tenant_id.is_empty(),
        actor_id_non_nil = !actor_id.is_nil(),
        customer_id_non_nil = !customer_id.is_nil(),
        order_id_non_nil = !order_id.is_nil(),
        owner_error_kind = ?error.kind,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        error_kind,
        public_code = code,
        status = %status,
        boundary = "commerce_storefront_order_http",
        "storefront Payment refund read failed with bounded diagnostics"
    );
    HttpError::new(status, code, message).with_retryable(error.retryable)
}

async fn current_storefront_customer_id(
    runtime: &CommerceHttpRuntime,
    tenant_id: Uuid,
    request_context: &RequestContext,
    auth: &rustok_api::AuthContext,
    operation: &'static str,
) -> HttpResult<Option<Uuid>> {
    let customer_context =
        super::storefront_customer_port_context(tenant_id, request_context, auth);
    match super::read_storefront_customer_projection(
        runtime,
        customer_context.clone(),
        tenant_id,
        auth,
    )
    .await
    {
        Ok(customer) => Ok(Some(customer.id)),
        Err(error) if super::customer_identity_missing(&error) => Ok(None),
        Err(error) => Err(map_storefront_customer_port_error(
            error,
            &customer_context,
            auth.user_id,
            operation,
        )),
    }
}

async fn read_storefront_order_projection(
    runtime: &CommerceHttpRuntime,
    tenant_id: Uuid,
    tenant_default_locale: &str,
    request_context: &RequestContext,
    auth: &rustok_api::AuthContext,
    customer_id: Uuid,
    order_id: Uuid,
    operation: &'static str,
) -> HttpResult<OrderResponse> {
    let read_context =
        storefront_order_read_port_context(tenant_id, auth, request_context, order_id, operation);
    runtime
        .order_read_port()
        .read_order_projection(
            read_context.clone(),
            ReadOrderProjectionRequest {
                order_id,
                tenant_default_locale: Some(tenant_default_locale.to_string()),
            },
        )
        .await
        .map_err(|error| {
            map_storefront_order_port_error(
                error,
                &read_context,
                STOREFRONT_ORDER_DETAIL_OPERATION,
                operation,
                auth.user_id,
                customer_id,
                order_id,
            )
        })
}

async fn ensure_customer_owns_order(
    runtime: &CommerceHttpRuntime,
    tenant_id: Uuid,
    tenant_default_locale: &str,
    request_context: &RequestContext,
    auth: &rustok_api::AuthContext,
    order_id: Uuid,
    operation: &'static str,
) -> HttpResult<Uuid> {
    let customer_id =
        current_storefront_customer_id(runtime, tenant_id, request_context, auth, operation)
            .await?
            .ok_or_else(|| {
                HttpError::unauthorized(
                    "commerce_store_customer_required",
                    "Customer account required",
                )
            })?;
    let order = read_storefront_order_projection(
        runtime,
        tenant_id,
        tenant_default_locale,
        request_context,
        auth,
        customer_id,
        order_id,
        operation,
    )
    .await?;

    if order.customer_id != Some(customer_id) {
        return Err(HttpError::forbidden(
            "commerce_store_order_access_denied",
            "Order does not belong to the current customer",
        ));
    }

    Ok(customer_id)
}

/// Get current storefront customer
#[utoipa::path(
    get,
    path = "/store/customers/me",
    tag = "store",
    responses(
        (status = 200, description = "Current customer", body = CustomerResponse),
        (status = 401, description = "Authentication required")
    )
)]
pub async fn get_me(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: rustok_api::AuthContext,
) -> HttpResult<Json<CustomerResponse>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if auth.user_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_user_id",
            "User ID must not be nil",
        ));
    }
    log_storefront_order_route_entry(
        STOREFRONT_ORDER_CUSTOMER_BOUNDARY,
        "get_me",
        tenant.id,
        auth.user_id,
        None,
    );

    super::ensure_storefront_channel_enabled(&runtime, &request_context).await?;

    let customer_context =
        super::storefront_customer_port_context(tenant.id, &request_context, &auth);
    let customer = super::read_storefront_customer_projection(
        &runtime,
        customer_context.clone(),
        tenant.id,
        &auth,
    )
    .await
    .map_err(|error| {
        map_storefront_customer_port_error(error, &customer_context, auth.user_id, "get_me")
    })?;
    Ok(Json(customer))
}

/// Get customer-owned storefront order
#[utoipa::path(
    get,
    path = "/store/orders/{id}",
    tag = "store",
    params(("id" = Uuid, Path, description = "Order ID")),
    responses(
        (status = 200, description = "Order details", body = OrderResponse),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Order access denied for the current customer"),
        (status = 404, description = "Order not found")
    )
)]
pub async fn get_order(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: rustok_api::AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<OrderResponse>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if auth.user_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_user_id",
            "User ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_order_id",
            "Order ID must not be nil",
        ));
    }
    log_storefront_order_route_entry(
        STOREFRONT_ORDER_CUSTOMER_BOUNDARY,
        "get_order",
        tenant.id,
        auth.user_id,
        Some(id),
    );

    super::ensure_storefront_channel_enabled(&runtime, &request_context).await?;

    let customer_id =
        current_storefront_customer_id(&runtime, tenant.id, &request_context, &auth, "get_order")
            .await?
            .ok_or_else(|| {
                HttpError::unauthorized(
                    "commerce_store_customer_required",
                    "Customer account required",
                )
            })?;
    let order = read_storefront_order_projection(
        &runtime,
        tenant.id,
        tenant.default_locale.as_str(),
        &request_context,
        &auth,
        customer_id,
        id,
        "get_order",
    )
    .await?;

    if order.customer_id != Some(customer_id) {
        return Err(HttpError::forbidden(
            "commerce_store_order_access_denied",
            "Order does not belong to the current customer",
        ));
    }

    Ok(Json(order))
}

/// Create a return request for the current customer's order.
#[utoipa::path(
    post,
    path = "/store/orders/{id}/returns",
    tag = "store",
    params(("id" = Uuid, Path, description = "Order ID")),
    request_body = CreateOrderReturnInput,
    responses(
        (status = 201, description = "Return created", body = OrderReturnResponse),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Order access denied for the current customer"),
        (status = 404, description = "Order not found")
    )
)]
pub async fn create_order_return(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: rustok_api::AuthContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<CreateOrderReturnInput>,
) -> HttpResult<(StatusCode, Json<OrderReturnResponse>)> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if auth.user_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_user_id",
            "User ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_order_id",
            "Order ID must not be nil",
        ));
    }
    log_storefront_order_route_entry(
        STOREFRONT_ORDER_CUSTOMER_BOUNDARY,
        "create_order_return",
        tenant.id,
        auth.user_id,
        Some(id),
    );

    super::ensure_storefront_channel_enabled(&runtime, &request_context).await?;

    let customer_id = ensure_customer_owns_order(
        &runtime,
        tenant.id,
        tenant.default_locale.as_str(),
        &request_context,
        &auth,
        id,
        "create_order_return_access",
    )
    .await?;

    let idempotency_key = require_idempotency_key(&headers)?;
    let command_context = storefront_order_return_command_context(
        tenant.id,
        &auth,
        &request_context,
        id,
        idempotency_key,
    );
    let created = runtime
        .order_post_order_command_port()
        .create_return(
            command_context.clone(),
            CreateOrderReturnRequest {
                order_id: id,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_storefront_order_command_port_error(
                error,
                &command_context,
                auth.user_id,
                customer_id,
                id,
            )
        })?;

    Ok((StatusCode::CREATED, Json(created)))
}

/// List return requests for the current customer's order.
#[utoipa::path(
    get,
    path = "/store/orders/{id}/returns",
    tag = "store",
    params(
        ("id" = Uuid, Path, description = "Order ID"),
        ("Idempotency-Key" = String, Header, description = "Stable write operation identity, maximum 191 bytes"),
        PaginationParams,
        ("status" = Option<String>, Query, description = "Optional return status filter")
    ),
    responses(
        (status = 200, description = "Order returns", body = PaginatedResponse<OrderReturnResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Order access denied for the current customer"),
        (status = 404, description = "Order not found")
    )
)]
pub async fn list_order_returns(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: rustok_api::AuthContext,
    Path(id): Path<Uuid>,
    Query(params): Query<StoreOrderReturnsParams>,
) -> HttpResult<Json<PaginatedResponse<OrderReturnResponse>>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if auth.user_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_user_id",
            "User ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_order_id",
            "Order ID must not be nil",
        ));
    }
    log_storefront_order_route_entry(
        STOREFRONT_ORDER_CUSTOMER_BOUNDARY,
        "list_order_returns",
        tenant.id,
        auth.user_id,
        Some(id),
    );

    super::ensure_storefront_channel_enabled(&runtime, &request_context).await?;

    let customer_id = ensure_customer_owns_order(
        &runtime,
        tenant.id,
        tenant.default_locale.as_str(),
        &request_context,
        &auth,
        id,
        "list_order_returns_access",
    )
    .await?;

    let read_context = storefront_order_read_port_context(
        tenant.id,
        &auth,
        &request_context,
        id,
        "list_order_returns",
    );
    let page = runtime
        .order_read_port()
        .list_order_return_projections(
            read_context.clone(),
            ListOrderReturnProjectionsRequest {
                page: params.pagination.page,
                per_page: params.pagination.per_page,
                order_id: Some(id),
                status: params.status,
            },
        )
        .await
        .map_err(|error| {
            map_storefront_order_port_error(
                error,
                &read_context,
                STOREFRONT_ORDER_RETURN_LIST_OPERATION,
                "list_order_returns",
                auth.user_id,
                customer_id,
                id,
            )
        })?;

    Ok(Json(PaginatedResponse {
        data: page.items,
        meta: PaginationMeta::new(
            params.pagination.page,
            params.pagination.limit(),
            page.total,
        ),
    }))
}

/// List refunds for the current customer's order
#[utoipa::path(
    get,
    path = "/store/orders/{id}/refunds",
    tag = "store",
    params(
        ("id" = Uuid, Path, description = "Order ID"),
        PaginationParams,
        ("status" = Option<String>, Query, description = "Optional refund status filter")
    ),
    responses(
        (status = 200, description = "Order refunds", body = PaginatedResponse<RefundResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Order access denied for the current customer"),
        (status = 404, description = "Order not found")
    )
)]
pub async fn list_order_refunds(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: rustok_api::AuthContext,
    Path(id): Path<Uuid>,
    Query(params): Query<StoreOrderRefundsParams>,
) -> HttpResult<Json<PaginatedResponse<RefundResponse>>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if auth.user_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_user_id",
            "User ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_order_id",
            "Order ID must not be nil",
        ));
    }
    log_storefront_order_route_entry(
        STOREFRONT_ORDER_PAYMENT_BOUNDARY,
        "list_order_refunds",
        tenant.id,
        auth.user_id,
        Some(id),
    );

    super::ensure_storefront_channel_enabled(&runtime, &request_context).await?;

    let customer_id = ensure_customer_owns_order(
        &runtime,
        tenant.id,
        tenant.default_locale.as_str(),
        &request_context,
        &auth,
        id,
        "list_order_refunds_access",
    )
    .await?;

    let payment_context = storefront_order_read_port_context(
        tenant.id,
        &auth,
        &request_context,
        id,
        "list_order_refunds",
    );
    let payment_request = ListRefundsByOrderRequest {
        order_id: id,
        page: params.pagination.page,
        per_page: params.pagination.per_page,
        status: params.status,
    };
    let page = runtime
        .payment_order_read_port()
        .list_refunds_by_order(payment_context.clone(), payment_request.clone())
        .await
        .map_err(|error| {
            map_storefront_payment_port_error(
                error,
                &payment_context,
                auth.user_id,
                customer_id,
                id,
            )
        })?;

    rustok_payment_ports::validate_payment_order_refund_page(tenant.id, &payment_request, &page)
        .map_err(|error| {
            map_storefront_payment_port_error(
                error,
                &payment_context,
                auth.user_id,
                customer_id,
                id,
            )
        })?;

    Ok(Json(PaginatedResponse {
        data: page.items,
        meta: PaginationMeta::new(
            params.pagination.page,
            params.pagination.limit(),
            page.total,
        ),
    }))
}

/// List order changes for the current customer's order
#[utoipa::path(
    get,
    path = "/store/orders/{id}/changes",
    tag = "store",
    params(
        ("id" = Uuid, Path, description = "Order ID"),
        PaginationParams,
        ("status" = Option<String>, Query, description = "Optional order change status filter"),
        ("change_type" = Option<String>, Query, description = "Optional change type filter")
    ),
    responses(
        (status = 200, description = "Order changes", body = PaginatedResponse<OrderChangeResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Order access denied for the current customer"),
        (status = 404, description = "Order not found")
    )
)]
pub async fn list_order_changes(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: rustok_api::AuthContext,
    Path(id): Path<Uuid>,
    Query(params): Query<StoreOrderChangesParams>,
) -> HttpResult<Json<PaginatedResponse<OrderChangeResponse>>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if auth.user_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_user_id",
            "User ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_order_id",
            "Order ID must not be nil",
        ));
    }
    log_storefront_order_route_entry(
        STOREFRONT_ORDER_CUSTOMER_BOUNDARY,
        "list_order_changes",
        tenant.id,
        auth.user_id,
        Some(id),
    );

    super::ensure_storefront_channel_enabled(&runtime, &request_context).await?;

    let customer_id = ensure_customer_owns_order(
        &runtime,
        tenant.id,
        tenant.default_locale.as_str(),
        &request_context,
        &auth,
        id,
        "list_order_changes_access",
    )
    .await?;

    let read_context = storefront_order_read_port_context(
        tenant.id,
        &auth,
        &request_context,
        id,
        "list_order_changes",
    );
    let page = runtime
        .order_read_port()
        .list_order_change_projections(
            read_context.clone(),
            ListOrderChangeProjectionsRequest {
                page: params.pagination.page,
                per_page: params.pagination.per_page,
                order_id: Some(id),
                status: params.status,
                change_type: params.change_type,
            },
        )
        .await
        .map_err(|error| {
            map_storefront_order_port_error(
                error,
                &read_context,
                STOREFRONT_ORDER_CHANGE_LIST_OPERATION,
                "list_order_changes",
                auth.user_id,
                customer_id,
                id,
            )
        })?;

    Ok(Json(PaginatedResponse {
        data: page.items,
        meta: PaginationMeta::new(
            params.pagination.page,
            params.pagination.limit(),
            page.total,
        ),
    }))
}
