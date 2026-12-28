use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use rustok_api::{
    AuthContext, Permission, PortActor, PortContext, PortError, PortErrorKind, RequestContext,
    TenantContext,
};
use rustok_payment_ports::{
    AuthorizeAdminPaymentCollectionRequest, CancelAdminPaymentCollectionRequest,
    CancelAdminRefundRequest, CaptureAdminPaymentCollectionRequest, CompleteAdminRefundRequest,
    CreateAdminRefundRequest, ListPaymentCollectionProjectionsRequest,
    ListRefundProjectionsRequest, ReadPaymentCollectionProjectionRequest,
    ReadRefundProjectionRequest,
};
use rustok_web::{HttpError, HttpResult};
use uuid::Uuid;

use super::{
    super::CommerceHttpRuntime,
    super::common::{PaginatedResponse, ensure_permissions},
    ListPaymentCollectionsParams, ListRefundsParams,
};
use crate::dto::{
    AuthorizePaymentInput, CancelPaymentInput, CancelRefundInput, CapturePaymentInput,
    CompleteRefundInput, CreateRefundInput, PaymentCollectionResponse, RefundResponse,
};

// The mounted HTTP surface delegates all Payment operations to selected owner ports.
const MAX_IDEMPOTENCY_KEY_LENGTH: usize = 191;
const MAX_REFUND_CREATION_KEY_LENGTH: usize = 191;
const ADMIN_PAYMENT_READ_OWNER: &str = "rustok_payment.admin_read";
const ADMIN_PAYMENT_READ_BOUNDARY: &str = "commerce_admin_payment_read_http";
const ADMIN_PAYMENT_COMMAND_OWNER: &str = "rustok_payment.admin_collection_command";
const ADMIN_PAYMENT_COMMAND_BOUNDARY: &str = "commerce_admin_payment_collection_command_http";
const ADMIN_REFUND_COMMAND_OWNER: &str = "rustok_payment.admin_refund_command";
const ADMIN_REFUND_COMMAND_BOUNDARY: &str = "commerce_admin_refund_command_http";

type AdminPaymentReadHttpPolicy = (StatusCode, &'static str, &'static str, &'static str);
type AdminPaymentCommandHttpPolicy = (StatusCode, &'static str, &'static str, &'static str);

fn admin_payment_context(
    tenant: &TenantContext,
    auth: &AuthContext,
    request_context: &RequestContext,
) -> PortContext {
    let mut context = PortContext::new(
        tenant.id.to_string(),
        PortActor::user(auth.user_id.to_string()),
        request_context.locale.as_str(),
        request_context.correlation_id.clone(),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    context.claims = auth.scopes.clone();
    context
        .claims
        .extend(auth.permissions.iter().map(ToString::to_string));
    match request_context.channel_slug.as_deref() {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

fn require_command_idempotency_key(headers: &HeaderMap) -> Result<String, HttpError> {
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

    if value.is_empty() || value.len() > MAX_IDEMPOTENCY_KEY_LENGTH {
        return Err(HttpError::new(
            StatusCode::BAD_REQUEST,
            "commerce_admin_idempotency_key_invalid",
            "Idempotency-Key header must contain 1 to 191 bytes",
        ));
    }

    Ok(value)
}

fn payment_read_error_policy(error: &PortError) -> AdminPaymentReadHttpPolicy {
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
            "unavailable",
        ),
        PortErrorKind::InvariantViolation => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "commerce_admin_payment_failed",
            "Payment operation could not be completed safely",
            "invariant_violation",
        ),
    }
}

fn payment_command_error_policy(error: &PortError) -> AdminPaymentCommandHttpPolicy {
    match error.code.as_str() {
        "payment.refund_reserved_reconciliation_required" => (
            StatusCode::CONFLICT,
            "commerce_admin_refund_reconciliation_required",
            "Refund remains reserved while the provider outcome is reconciled",
            "refund_reconciliation_required",
        ),
        "payment.refund_reserved_provider_unavailable" => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_refund_provider_unavailable",
            "Refund remains reserved and the provider operation may be retried safely",
            "refund_provider_unavailable",
        ),
        "payment.provider_unavailable" => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_payment_provider_unavailable",
            "Payment provider is temporarily unavailable",
            "provider_unavailable",
        ),
        "payment.provider_invalid_response" => (
            StatusCode::BAD_GATEWAY,
            "commerce_admin_payment_provider_invalid_response",
            "Payment provider returned an invalid response; reconciliation may be required",
            "provider_invalid_response",
        ),
        "payment.provider_outcome_unknown" => (
            StatusCode::CONFLICT,
            "commerce_admin_payment_reconciliation_required",
            "Payment provider outcome is unknown and requires reconciliation",
            "provider_outcome_unknown",
        ),
        "payment.provider_not_configured" => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_payment_provider_not_configured",
            "Payment provider is not configured for this tenant",
            "provider_configuration",
        ),
        "payment.provider_rejected" | "payment.invalid_transition" => (
            StatusCode::CONFLICT,
            "commerce_admin_payment_state_conflict",
            "Payment operation conflicts with the current state",
            "state_conflict",
        ),
        "payment.database_unavailable" => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_payment_storage_unavailable",
            "Payment storage is temporarily unavailable",
            "database",
        ),
        _ => match &error.kind {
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
                "unavailable",
            ),
            PortErrorKind::InvariantViolation => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "commerce_admin_payment_failed",
                "Payment operation could not be completed safely",
                "invariant_violation",
            ),
        },
    }
}

fn map_payment_read_error(
    tenant_id: Uuid,
    actor_id: Uuid,
    resource_id: Option<Uuid>,
    operation: &'static str,
    context: &PortContext,
    error: PortError,
) -> HttpError {
    let (status, code, message, error_kind) = payment_read_error_policy(&error);
    tracing::error!(
        owner = ADMIN_PAYMENT_READ_OWNER,
        tenant_id_non_nil = !tenant_id.is_nil(),
        actor_id_non_nil = !actor_id.is_nil(),
        resource_id_present = resource_id.is_some(),
        resource_id_non_nil = resource_id.map(|value| !value.is_nil()).unwrap_or(false),
        operation,
        correlation_id = %context.correlation_id,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        error_kind,
        public_code = code,
        status = %status,
        boundary = ADMIN_PAYMENT_READ_BOUNDARY,
        "commerce admin payment owner read failed"
    );
    HttpError::new(status, code, message).with_retryable(error.retryable)
}

pub(super) fn map_payment_command_error(
    tenant_id: Uuid,
    actor_id: Uuid,
    collection_id: Uuid,
    operation: &'static str,
    context: &PortContext,
    error: PortError,
) -> HttpError {
    let (status, code, message, error_kind) = payment_command_error_policy(&error);
    tracing::error!(
        owner = ADMIN_PAYMENT_COMMAND_OWNER,
        tenant_id_non_nil = !tenant_id.is_nil(),
        actor_id_non_nil = !actor_id.is_nil(),
        collection_id_non_nil = !collection_id.is_nil(),
        operation,
        correlation_id = %context.correlation_id,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        error_kind,
        public_code = code,
        status = %status,
        boundary = ADMIN_PAYMENT_COMMAND_BOUNDARY,
        "commerce admin payment owner command failed"
    );
    HttpError::new(status, code, message).with_retryable(error.retryable)
}

fn map_refund_command_error(
    tenant_id: Uuid,
    actor_id: Uuid,
    collection_id: Option<Uuid>,
    refund_id: Option<Uuid>,
    operation: &'static str,
    context: &PortContext,
    error: PortError,
) -> HttpError {
    let (status, code, message, error_kind) = payment_command_error_policy(&error);
    tracing::error!(
        owner = ADMIN_REFUND_COMMAND_OWNER,
        tenant_id_non_nil = !tenant_id.is_nil(),
        actor_id_non_nil = !actor_id.is_nil(),
        collection_id_present = collection_id.is_some(),
        collection_id_non_nil = collection_id.map(|value| !value.is_nil()).unwrap_or(false),
        refund_id_present = refund_id.is_some(),
        refund_id_non_nil = refund_id.map(|value| !value.is_nil()).unwrap_or(false),
        operation,
        correlation_id = %context.correlation_id,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        error_kind,
        public_code = code,
        status = %status,
        boundary = ADMIN_REFUND_COMMAND_BOUNDARY,
        "commerce admin refund owner command failed"
    );
    HttpError::new(status, code, message).with_retryable(error.retryable)
}

#[utoipa::path(
    get,
    path = "/admin/payment-collections",
    tag = "admin",
    params(ListPaymentCollectionsParams),
    responses((status = 200, description = "Payment collections", body = PaginatedResponse<PaymentCollectionResponse>), (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"))
)]
pub async fn list_payment_collections(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Query(params): Query<ListPaymentCollectionsParams>,
) -> HttpResult<Json<PaginatedResponse<PaymentCollectionResponse>>> {
    ensure_permissions(
        &auth,
        &[Permission::PAYMENTS_READ],
        "Permission denied: payments:read required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_PAYMENT_READ_BOUNDARY,
        operation = "list_payment_collections",
        correlation_id = %request_context.correlation_id,
        "handling list_payment_collections"
    );
    let pagination = params.pagination.unwrap_or_default();
    let context = admin_payment_context(&tenant, &auth, &request_context);
    let request = ListPaymentCollectionProjectionsRequest {
        page: pagination.page(),
        per_page: pagination.limit(),
        status: params.status,
        order_id: params.order_id,
        cart_id: params.cart_id,
        customer_id: params.customer_id,
    };
    let page = runtime
        .payment_admin_read_port()
        .list_payment_collection_projections(context.clone(), request.clone())
        .await
        .map_err(|error| {
            map_payment_read_error(
                tenant.id,
                auth.user_id,
                None,
                "list_payment_collections",
                &context,
                error,
            )
        })?;
    rustok_payment_ports::validate_payment_collection_projection_page(tenant.id, &request, &page)
        .map_err(|error| {
        map_payment_read_error(
            tenant.id,
            auth.user_id,
            None,
            "list_payment_collections",
            &context,
            error,
        )
    })?;
    Ok(Json(PaginatedResponse {
        data: page.items,
        meta: super::super::common::PaginationMeta::new(
            pagination.page(),
            pagination.limit(),
            page.total,
        ),
    }))
}

#[utoipa::path(
    get,
    path = "/admin/payment-collections/{id}",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Payment collection ID")),
    responses((status = 200, description = "Payment collection details", body = PaymentCollectionResponse), (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"), (status = 404, description = "Payment collection not found"))
)]
pub async fn show_payment_collection(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<PaymentCollectionResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::PAYMENTS_READ],
        "Permission denied: payments:read required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_payment_collection_id",
            "Payment collection ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_PAYMENT_READ_BOUNDARY,
        operation = "show_payment_collection",
        correlation_id = %request_context.correlation_id,
        "handling show_payment_collection"
    );
    let context = admin_payment_context(&tenant, &auth, &request_context);
    let request = ReadPaymentCollectionProjectionRequest { collection_id: id };
    let collection = runtime
        .payment_admin_read_port()
        .read_payment_collection_projection(context.clone(), request.clone())
        .await
        .map_err(|error| {
            map_payment_read_error(
                tenant.id,
                auth.user_id,
                Some(id),
                "show_payment_collection",
                &context,
                error,
            )
        })?;
    rustok_payment_ports::validate_payment_collection_projection_response(
        tenant.id,
        &request,
        &collection,
    )
    .map_err(|error| {
        map_payment_read_error(
            tenant.id,
            auth.user_id,
            Some(id),
            "show_payment_collection",
            &context,
            error,
        )
    })?;
    Ok(Json(collection))
}

#[utoipa::path(
    post,
    path = "/admin/payment-collections/{id}/authorize",
    tag = "admin",
    params(
        ("id" = Uuid, Path, description = "Payment collection ID"),
        ("Idempotency-Key" = String, Header, description = "Stable write operation identity, maximum 191 bytes"),
    ),
    request_body = AuthorizePaymentInput,
    responses((status = 200, description = "Payment collection authorized", body = PaymentCollectionResponse), (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"), (status = 404, description = "Payment collection not found"))
)]
pub async fn authorize_payment_collection(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<AuthorizePaymentInput>,
) -> HttpResult<Json<PaymentCollectionResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::PAYMENTS_UPDATE],
        "Permission denied: payments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_payment_collection_id",
            "Payment collection ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_PAYMENT_COMMAND_BOUNDARY,
        operation = "authorize_payment_collection",
        correlation_id = %request_context.correlation_id,
        "handling authorize_payment_collection"
    );
    let idempotency_key = require_command_idempotency_key(&headers)?;
    let context = admin_payment_context(&tenant, &auth, &request_context)
        .with_idempotency_key(idempotency_key);
    let collection = runtime
        .payment_admin_collection_command_port()
        .authorize_payment_collection(
            context.clone(),
            AuthorizeAdminPaymentCollectionRequest {
                collection_id: id,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_payment_command_error(
                tenant.id,
                auth.user_id,
                id,
                "authorize_payment_collection",
                &context,
                error,
            )
        })?;
    rustok_payment_ports::validate_admin_collection_command_response(tenant.id, id, &collection)
        .map_err(|error| {
            map_payment_command_error(
                tenant.id,
                auth.user_id,
                id,
                "authorize_payment_collection",
                &context,
                error,
            )
        })?;
    Ok(Json(collection))
}

#[utoipa::path(
    post,
    path = "/admin/payment-collections/{id}/capture",
    tag = "admin",
    params(
        ("id" = Uuid, Path, description = "Payment collection ID"),
        ("Idempotency-Key" = String, Header, description = "Stable write operation identity, maximum 191 bytes"),
    ),
    request_body = CapturePaymentInput,
    responses((status = 200, description = "Payment collection captured", body = PaymentCollectionResponse), (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"), (status = 404, description = "Payment collection not found"))
)]
pub async fn capture_payment_collection(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<CapturePaymentInput>,
) -> HttpResult<Json<PaymentCollectionResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::PAYMENTS_UPDATE],
        "Permission denied: payments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_payment_collection_id",
            "Payment collection ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_PAYMENT_COMMAND_BOUNDARY,
        operation = "capture_payment_collection",
        correlation_id = %request_context.correlation_id,
        "handling capture_payment_collection"
    );
    let idempotency_key = require_command_idempotency_key(&headers)?;
    let context = admin_payment_context(&tenant, &auth, &request_context)
        .with_idempotency_key(idempotency_key);
    let collection = runtime
        .payment_admin_collection_command_port()
        .capture_payment_collection(
            context.clone(),
            CaptureAdminPaymentCollectionRequest {
                collection_id: id,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_payment_command_error(
                tenant.id,
                auth.user_id,
                id,
                "capture_payment_collection",
                &context,
                error,
            )
        })?;
    rustok_payment_ports::validate_admin_collection_command_response(tenant.id, id, &collection)
        .map_err(|error| {
            map_payment_command_error(
                tenant.id,
                auth.user_id,
                id,
                "capture_payment_collection",
                &context,
                error,
            )
        })?;
    Ok(Json(collection))
}

#[utoipa::path(
    post,
    path = "/admin/payment-collections/{id}/cancel",
    tag = "admin",
    params(
        ("id" = Uuid, Path, description = "Payment collection ID"),
        ("Idempotency-Key" = String, Header, description = "Stable write operation identity, maximum 191 bytes"),
    ),
    request_body = CancelPaymentInput,
    responses((status = 200, description = "Payment collection cancelled", body = PaymentCollectionResponse), (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"), (status = 404, description = "Payment collection not found"))
)]
pub async fn cancel_payment_collection(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<CancelPaymentInput>,
) -> HttpResult<Json<PaymentCollectionResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::PAYMENTS_UPDATE],
        "Permission denied: payments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_payment_collection_id",
            "Payment collection ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_PAYMENT_COMMAND_BOUNDARY,
        operation = "cancel_payment_collection",
        correlation_id = %request_context.correlation_id,
        "handling cancel_payment_collection"
    );
    let idempotency_key = require_command_idempotency_key(&headers)?;
    let context = admin_payment_context(&tenant, &auth, &request_context)
        .with_idempotency_key(idempotency_key);
    let collection = runtime
        .payment_admin_collection_command_port()
        .cancel_payment_collection(
            context.clone(),
            CancelAdminPaymentCollectionRequest {
                collection_id: id,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_payment_command_error(
                tenant.id,
                auth.user_id,
                id,
                "cancel_payment_collection",
                &context,
                error,
            )
        })?;
    rustok_payment_ports::validate_admin_collection_command_response(tenant.id, id, &collection)
        .map_err(|error| {
            map_payment_command_error(
                tenant.id,
                auth.user_id,
                id,
                "cancel_payment_collection",
                &context,
                error,
            )
        })?;
    Ok(Json(collection))
}

#[utoipa::path(
    post,
    path = "/admin/payment-collections/{id}/refunds",
    tag = "admin",
    params(
        ("id" = Uuid, Path, description = "Payment collection ID"),
        ("Idempotency-Key" = String, Header, description = "Stable refund creation identity, maximum 191 bytes")
    ),
    request_body = CreateRefundInput,
    responses(
        (status = 201, description = "Refund created or replayed", body = RefundResponse),
        (status = 400, description = "Missing, invalid, or conflicting idempotency key"),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Payment collection not found")
    )
)]
pub async fn create_refund(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<CreateRefundInput>,
) -> HttpResult<(StatusCode, Json<RefundResponse>)> {
    ensure_permissions(
        &auth,
        &[Permission::PAYMENTS_UPDATE],
        "Permission denied: payments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_payment_collection_id",
            "Payment collection ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_REFUND_COMMAND_BOUNDARY,
        operation = "create_refund",
        correlation_id = %request_context.correlation_id,
        "handling create_refund"
    );
    let creation_key = refund_creation_key(&headers)?;
    let context = admin_payment_context(&tenant, &auth, &request_context)
        .with_idempotency_key(creation_key.clone());
    let amount = input.amount;
    let refund = runtime
        .payment_admin_refund_command_port()
        .create_refund(
            context.clone(),
            CreateAdminRefundRequest {
                collection_id: id,
                creation_key,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_refund_command_error(
                tenant.id,
                auth.user_id,
                Some(id),
                None,
                "create_refund",
                &context,
                error,
            )
        })?;
    rustok_payment_ports::validate_admin_refund_creation_response(tenant.id, id, amount, &refund)
        .map_err(|error| {
        map_refund_command_error(
            tenant.id,
            auth.user_id,
            Some(id),
            None,
            "create_refund",
            &context,
            error,
        )
    })?;
    Ok((StatusCode::CREATED, Json(refund)))
}

#[utoipa::path(
    get,
    path = "/admin/refunds",
    tag = "admin",
    params(ListRefundsParams),
    responses((status = 200, description = "Refunds", body = PaginatedResponse<RefundResponse>), (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"))
)]
pub async fn list_refunds(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Query(params): Query<ListRefundsParams>,
) -> HttpResult<Json<PaginatedResponse<RefundResponse>>> {
    ensure_permissions(
        &auth,
        &[Permission::PAYMENTS_READ],
        "Permission denied: payments:read required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_PAYMENT_READ_BOUNDARY,
        operation = "list_refunds",
        correlation_id = %request_context.correlation_id,
        "handling list_refunds"
    );
    let pagination = params.pagination.unwrap_or_default();
    let context = admin_payment_context(&tenant, &auth, &request_context);
    let request = ListRefundProjectionsRequest {
        page: pagination.page(),
        per_page: pagination.limit(),
        payment_collection_id: params.payment_collection_id,
        order_id: params.order_id,
        status: params.status,
    };
    let page = runtime
        .payment_admin_read_port()
        .list_refund_projections(context.clone(), request.clone())
        .await
        .map_err(|error| {
            map_payment_read_error(
                tenant.id,
                auth.user_id,
                None,
                "list_refunds",
                &context,
                error,
            )
        })?;
    rustok_payment_ports::validate_refund_projection_page(tenant.id, &request, &page).map_err(
        |error| {
            map_payment_read_error(
                tenant.id,
                auth.user_id,
                None,
                "list_refunds",
                &context,
                error,
            )
        },
    )?;
    Ok(Json(PaginatedResponse {
        data: page.items,
        meta: super::super::common::PaginationMeta::new(
            pagination.page(),
            pagination.limit(),
            page.total,
        ),
    }))
}

#[utoipa::path(
    get,
    path = "/admin/refunds/{id}",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Refund ID")),
    responses((status = 200, description = "Refund details", body = RefundResponse), (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"), (status = 404, description = "Refund not found"))
)]
pub async fn show_refund(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<RefundResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::PAYMENTS_READ],
        "Permission denied: payments:read required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_refund_id",
            "Refund ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_PAYMENT_READ_BOUNDARY,
        operation = "show_refund",
        correlation_id = %request_context.correlation_id,
        "handling show_refund"
    );
    let context = admin_payment_context(&tenant, &auth, &request_context);
    let request = ReadRefundProjectionRequest { refund_id: id };
    let refund = runtime
        .payment_admin_read_port()
        .read_refund_projection(context.clone(), request.clone())
        .await
        .map_err(|error| {
            map_payment_read_error(
                tenant.id,
                auth.user_id,
                Some(id),
                "show_refund",
                &context,
                error,
            )
        })?;
    rustok_payment_ports::validate_refund_projection_response(tenant.id, &request, &refund)
        .map_err(|error| {
            map_payment_read_error(
                tenant.id,
                auth.user_id,
                Some(id),
                "show_refund",
                &context,
                error,
            )
        })?;
    Ok(Json(refund))
}

#[utoipa::path(
    post,
    path = "/admin/refunds/{id}/complete",
    tag = "admin",
    params(
        ("id" = Uuid, Path, description = "Refund ID"),
        ("Idempotency-Key" = String, Header, description = "Stable write operation identity, maximum 191 bytes"),
    ),
    request_body = CompleteRefundInput,
    responses((status = 200, description = "Refund completed", body = RefundResponse), (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"), (status = 404, description = "Refund not found"))
)]
pub async fn complete_refund(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<CompleteRefundInput>,
) -> HttpResult<Json<RefundResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::PAYMENTS_UPDATE],
        "Permission denied: payments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_refund_id",
            "Refund ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_REFUND_COMMAND_BOUNDARY,
        operation = "complete_refund",
        correlation_id = %request_context.correlation_id,
        "handling complete_refund"
    );
    let idempotency_key = require_command_idempotency_key(&headers)?;
    let context = admin_payment_context(&tenant, &auth, &request_context)
        .with_idempotency_key(idempotency_key);
    let refund = runtime
        .payment_admin_refund_command_port()
        .complete_refund(
            context.clone(),
            CompleteAdminRefundRequest {
                refund_id: id,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_refund_command_error(
                tenant.id,
                auth.user_id,
                None,
                Some(id),
                "complete_refund",
                &context,
                error,
            )
        })?;
    rustok_payment_ports::validate_admin_refund_transition_response(tenant.id, id, &refund)
        .map_err(|error| {
            map_refund_command_error(
                tenant.id,
                auth.user_id,
                None,
                Some(id),
                "complete_refund",
                &context,
                error,
            )
        })?;
    Ok(Json(refund))
}

#[utoipa::path(
    post,
    path = "/admin/refunds/{id}/cancel",
    tag = "admin",
    params(
        ("id" = Uuid, Path, description = "Refund ID"),
        ("Idempotency-Key" = String, Header, description = "Stable write operation identity, maximum 191 bytes"),
    ),
    request_body = CancelRefundInput,
    responses((status = 200, description = "Refund cancelled", body = RefundResponse), (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"), (status = 404, description = "Refund not found"))
)]
pub async fn cancel_refund(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<CancelRefundInput>,
) -> HttpResult<Json<RefundResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::PAYMENTS_UPDATE],
        "Permission denied: payments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_refund_id",
            "Refund ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_REFUND_COMMAND_BOUNDARY,
        operation = "cancel_refund",
        correlation_id = %request_context.correlation_id,
        "handling cancel_refund"
    );
    let idempotency_key = require_command_idempotency_key(&headers)?;
    let context = admin_payment_context(&tenant, &auth, &request_context)
        .with_idempotency_key(idempotency_key);
    let refund = runtime
        .payment_admin_refund_command_port()
        .cancel_refund(
            context.clone(),
            CancelAdminRefundRequest {
                refund_id: id,
                input,
            },
        )
        .await
        .map_err(|error| {
            map_refund_command_error(
                tenant.id,
                auth.user_id,
                None,
                Some(id),
                "cancel_refund",
                &context,
                error,
            )
        })?;
    rustok_payment_ports::validate_admin_refund_transition_response(tenant.id, id, &refund)
        .map_err(|error| {
            map_refund_command_error(
                tenant.id,
                auth.user_id,
                None,
                Some(id),
                "cancel_refund",
                &context,
                error,
            )
        })?;
    Ok(Json(refund))
}

fn refund_creation_key(headers: &HeaderMap) -> HttpResult<String> {
    let value = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::bad_request(
                "refund_idempotency_key_required",
                "Idempotency-Key header is required",
            )
        })?;
    if value.len() > MAX_REFUND_CREATION_KEY_LENGTH {
        return Err(HttpError::bad_request(
            "refund_idempotency_key_invalid",
            format!("Idempotency-Key must contain at most {MAX_REFUND_CREATION_KEY_LENGTH} bytes"),
        ));
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payment_retry_keeps_the_caller_key_but_uses_each_requests_correlation() {
        let tenant = TenantContext {
            id: Uuid::from_u128(1),
            name: "Test tenant".into(),
            slug: "test".into(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        let auth = AuthContext {
            user_id: Uuid::from_u128(2),
            session_id: Uuid::from_u128(3),
            tenant_id: tenant.id,
            permissions: vec![],
            client_id: None,
            scopes: vec![],
            grant_type: "password".into(),
        };
        let mut request = RequestContext {
            tenant_id: tenant.id,
            user_id: Some(auth.user_id),
            channel_id: None,
            channel_slug: Some("retail".into()),
            channel_resolution_source: None,
            locale: "fr".into(),
            correlation_id: "payment-request-1".into(),
        };
        let mut headers = HeaderMap::new();
        headers.insert("idempotency-key", "caller-key".parse().unwrap());

        let read = admin_payment_context(&tenant, &auth, &request);
        let first = read
            .clone()
            .with_idempotency_key(require_command_idempotency_key(&headers).unwrap());
        request.correlation_id = "payment-request-2".into();
        let retry = admin_payment_context(&tenant, &auth, &request)
            .with_idempotency_key(require_command_idempotency_key(&headers).unwrap());

        assert_eq!(read.idempotency_key, None);
        assert_eq!(first.correlation_id, "payment-request-1");
        assert_eq!(retry.correlation_id, "payment-request-2");
        assert_eq!(first.idempotency_key.as_deref(), Some("caller-key"));
        assert_eq!(first.idempotency_key, retry.idempotency_key);
        assert_eq!(retry.channel.as_deref(), Some("retail"));
        assert_eq!(retry.locale, "fr");
    }
}
