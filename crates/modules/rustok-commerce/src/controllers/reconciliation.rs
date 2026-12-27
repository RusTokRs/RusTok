use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::{get, post},
};
use rustok_api::{AuthContext, Permission, PortContext, RequestContext, TenantContext};
use rustok_fulfillment::FulfillmentError;
use rustok_fulfillment_ports::FulfillmentProviderOperationResult;
use rustok_fulfillment_ports::{
    FulfillmentProviderResolution, QuarantineStaleFulfillmentOperationsRequest,
    ResolveFulfillmentProviderOperationRequest, RetryCreateLabelRequest,
};
use rustok_fulfillment_ports::{
    FulfillmentReconciliationOperation, ListFulfillmentReconciliationRequest,
};
use rustok_web::{HttpError, HttpResult};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::CommerceHttpRuntime;
use crate::{FulfillmentOrchestrationError, FulfillmentReconciliationService};

const ADMIN_RECONCILIATION_FULFILLMENT_OWNER: &str = "rustok_fulfillment.admin_reconciliation";
const ADMIN_RECONCILIATION_ORCHESTRATION_OWNER: &str = "rustok_commerce.fulfillment_reconciliation";
const ADMIN_RECONCILIATION_BOUNDARY: &str = "commerce_admin_reconciliation_http";

#[derive(Clone, Copy)]
struct AdminReconciliationErrorContext {
    tenant_id: Uuid,
    actor_id: Uuid,
    provider_operation_id: Option<Uuid>,
    operation: &'static str,
}

impl AdminReconciliationErrorContext {
    fn new(
        tenant_id: Uuid,
        actor_id: Uuid,
        provider_operation_id: Option<Uuid>,
        operation: &'static str,
    ) -> Self {
        Self {
            tenant_id,
            actor_id,
            provider_operation_id,
            operation,
        }
    }
}

struct AdminReconciliationDiagnosticContext {
    tenant_id: &'static str,
    actor_id: &'static str,
    provider_operation_id: &'static str,
    operation: &'static str,
}

impl From<&AdminReconciliationErrorContext> for AdminReconciliationDiagnosticContext {
    fn from(context: &AdminReconciliationErrorContext) -> Self {
        Self {
            tenant_id: uuid_shape(context.tenant_id),
            actor_id: uuid_shape(context.actor_id),
            provider_operation_id: optional_uuid_shape(context.provider_operation_id),
            operation: context.operation,
        }
    }
}

struct AdminReconciliationDiagnosticError;

impl std::fmt::Debug for AdminReconciliationDiagnosticError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("redacted")
    }
}

fn uuid_shape(value: Uuid) -> &'static str {
    if value.is_nil() { "nil" } else { "non_nil" }
}

fn optional_uuid_shape(value: Option<Uuid>) -> &'static str {
    match value {
        None => "absent",
        Some(value) if value.is_nil() => "present_nil",
        Some(_) => "present_non_nil",
    }
}

#[derive(Debug, Clone, Deserialize, ToSchema, IntoParams)]
pub struct ListReconciliationParams {
    pub limit: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct QuarantineStaleInput {
    pub stale_after_seconds: u64,
    pub limit: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ResolveUnknownFailedInput {
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ResolveUnknownSucceededInput {
    pub provider_result: FulfillmentProviderOperationResult,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct QuarantineStaleResponse {
    pub quarantined: u64,
}
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AdminReconciliationProviderOperationResponse {
    pub id: Uuid,
    pub fulfillment_id: Uuid,
    pub operation: String,
    pub provider_id: String,
    pub status: String,
    pub provider_reference: Option<String>,
    pub provider_result_present: bool,
    pub error_present: bool,
    pub created_at: String,
    pub updated_at: String,
    pub provider_completed_at: Option<String>,
    pub committed_at: Option<String>,
}

impl From<FulfillmentReconciliationOperation> for AdminReconciliationProviderOperationResponse {
    fn from(operation: FulfillmentReconciliationOperation) -> Self {
        Self {
            id: operation.id,
            fulfillment_id: operation.fulfillment_id,
            operation: operation.operation,
            provider_id: operation.provider_id,
            status: operation.status,
            provider_reference: operation.provider_reference,
            provider_result_present: operation.provider_result_present,
            error_present: operation.error_present,
            created_at: operation.created_at.to_rfc3339(),
            updated_at: operation.updated_at.to_rfc3339(),
            provider_completed_at: operation
                .provider_completed_at
                .map(|value| value.to_rfc3339()),
            committed_at: operation.committed_at.map(|value| value.to_rfc3339()),
        }
    }
}

pub fn axum_router() -> Router<CommerceHttpRuntime> {
    Router::new()
        .route("/reconciliation", get(list_reconciliation_required))
        .route("/quarantine-stale", post(quarantine_stale_executing))
        .route("/{id}/resolve-failed", post(resolve_unknown_as_failed))
        .route(
            "/{id}/resolve-succeeded",
            post(resolve_unknown_as_succeeded),
        )
        .route("/{id}/retry-local", post(retry_local_persistence))
        .route("/{id}/retry-create-label", post(retry_create_label))
}

#[utoipa::path(
    get,
    path = "/admin/fulfillment-provider-operations/reconciliation",
    tag = "admin",
    params(ListReconciliationParams),
    responses(
        (status = 200, description = "Provider operations requiring reconciliation", body = Vec<AdminReconciliationProviderOperationResponse>),
        (status = 401, description = "Authentication is required"),
        (status = 403, description = "fulfillments:manage is required"),
        (status = 503, description = "Recovery storage is unavailable")
    )
)]
pub async fn list_reconciliation_required(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Query(params): Query<ListReconciliationParams>,
) -> HttpResult<Json<Vec<AdminReconciliationProviderOperationResponse>>> {
    require_manage_permission(&auth)?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_tenant",
            "Tenant ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_RECONCILIATION_BOUNDARY,
        operation = "list_reconciliation_required",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        limit = ?params.limit,
        "listing reconciliation required provider operations"
    );
    if auth.tenant_id != tenant.id || request_context.tenant_id != tenant.id {
        return Err(HttpError::new(
            axum::http::StatusCode::FORBIDDEN,
            "commerce_permission_denied",
            "Permission denied",
        ));
    }
    let diagnostic = AdminReconciliationErrorContext::new(
        tenant.id,
        auth.user_id,
        None,
        "list_reconciliation_required",
    );
    let deadline = std::time::Duration::from_secs(2);
    let mut context = PortContext::new(
        tenant.id.to_string(),
        auth.port_actor(),
        request_context.locale,
        request_context.correlation_id,
    )
    .with_deadline(deadline)
    .with_claim(Permission::FULFILLMENTS_MANAGE.to_string());
    if let Some(channel) = request_context.channel_slug {
        context = context.with_channel(channel);
    }
    let request = ListFulfillmentReconciliationRequest::new(params.limit.unwrap_or(100));
    let limit = request.limit;
    let port = runtime.fulfillment_read_port();
    let operations = tokio::time::timeout(
        deadline,
        port.list_reconciliation_operations(context, request),
    )
    .await
    .map_err(|_| {
        map_reconciliation_port_error(
            diagnostic,
            rustok_api::PortError::timeout(
                "fulfillment.deadline_exceeded",
                "Fulfillment reconciliation read timed out",
            ),
        )
    })?
    .map_err(|error| map_reconciliation_port_error(diagnostic, error))?;
    let mut identities = std::collections::HashSet::new();
    if operations.len() as u64 > limit
        || operations.iter().any(|row| {
            row.tenant_id != tenant.id
                || row.id.is_nil()
                || row.fulfillment_id.is_nil()
                || !identities.insert(row.id)
        })
    {
        return Err(map_reconciliation_port_error(
            diagnostic,
            rustok_api::PortError::new(
                rustok_api::PortErrorKind::InvariantViolation,
                "fulfillment.reconciliation_projection_invalid",
                "Fulfillment returned an invalid reconciliation list",
                false,
            ),
        ));
    }
    Ok(Json(operations.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    post,
    path = "/admin/fulfillment-provider-operations/quarantine-stale",
    tag = "admin",
    request_body = QuarantineStaleInput,
    responses(
        (status = 200, description = "Stale provider operations quarantined", body = QuarantineStaleResponse),
        (status = 400, description = "Invalid request"),
        (status = 401, description = "Authentication is required"),
        (status = 403, description = "fulfillments:manage is required"),
        (status = 503, description = "Recovery storage is unavailable")
    )
)]
pub async fn quarantine_stale_executing(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request: RequestContext,
    Json(input): Json<QuarantineStaleInput>,
) -> HttpResult<Json<QuarantineStaleResponse>> {
    require_manage_permission(&auth)?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_tenant",
            "Tenant ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_RECONCILIATION_BOUNDARY,
        operation = "quarantine_stale_executing",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        stale_after_seconds = input.stale_after_seconds,
        limit = ?input.limit,
        "quarantining stale executing provider operations"
    );
    let diagnostic = AdminReconciliationErrorContext::new(
        tenant.id,
        auth.user_id,
        None,
        "quarantine_stale_executing",
    );
    let call = provider_reconciliation_call(&tenant, &auth, request)?;
    let batch = QuarantineStaleFulfillmentOperationsRequest::new(
        input.stale_after_seconds,
        input.limit.unwrap_or(100),
    );
    let quarantined = runtime
        .fulfillment_admin_command_port()
        .quarantine_stale_provider_operations(call, batch)
        .await
        .map_err(|error| map_reconciliation_port_error(diagnostic, error))?;
    if quarantined > batch.limit {
        return Err(map_reconciliation_port_error(
            diagnostic,
            rustok_api::PortError::invariant_violation(
                "fulfillment.quarantine_count_invalid",
                "Fulfillment returned a count above the batch limit",
            ),
        ));
    }
    Ok(Json(QuarantineStaleResponse { quarantined }))
}

#[utoipa::path(
    post,
    path = "/admin/fulfillment-provider-operations/{id}/resolve-failed",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Provider operation ID")),
    request_body = ResolveUnknownFailedInput,
    responses(
        (status = 200, description = "Provider operation resolved as failed", body = AdminReconciliationProviderOperationResponse),
        (status = 400, description = "Invalid request or operation state"),
        (status = 401, description = "Authentication is required"),
        (status = 403, description = "fulfillments:manage is required"),
        (status = 503, description = "Recovery storage is unavailable")
    )
)]
pub async fn resolve_unknown_as_failed(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(operation_id): Path<Uuid>,
    Json(input): Json<ResolveUnknownFailedInput>,
) -> HttpResult<Json<AdminReconciliationProviderOperationResponse>> {
    resolve_provider_operation(
        &runtime,
        tenant,
        auth,
        request_context,
        operation_id,
        "resolve_unknown_as_failed",
        FulfillmentProviderResolution::Failed {
            reason: input.reason,
        },
    )
    .await
}

#[utoipa::path(
    post,
    path = "/admin/fulfillment-provider-operations/{id}/resolve-succeeded",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Provider operation ID")),
    request_body = ResolveUnknownSucceededInput,
    responses(
        (status = 200, description = "Provider operation resolved as succeeded", body = AdminReconciliationProviderOperationResponse),
        (status = 400, description = "Invalid request or provider result"),
        (status = 401, description = "Authentication is required"),
        (status = 403, description = "fulfillments:manage is required"),
        (status = 500, description = "Provider result could not be encoded safely"),
        (status = 503, description = "Recovery storage is unavailable")
    )
)]
pub async fn resolve_unknown_as_succeeded(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(operation_id): Path<Uuid>,
    Json(input): Json<ResolveUnknownSucceededInput>,
) -> HttpResult<Json<AdminReconciliationProviderOperationResponse>> {
    resolve_provider_operation(
        &runtime,
        tenant,
        auth,
        request_context,
        operation_id,
        "resolve_unknown_as_succeeded",
        FulfillmentProviderResolution::Succeeded {
            provider_result: input.provider_result,
        },
    )
    .await
}

async fn resolve_provider_operation(
    runtime: &CommerceHttpRuntime,
    tenant: TenantContext,
    auth: AuthContext,
    request: RequestContext,
    operation_id: Uuid,
    action: &'static str,
    resolution: FulfillmentProviderResolution,
) -> HttpResult<Json<AdminReconciliationProviderOperationResponse>> {
    require_manage_permission(&auth)?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_tenant",
            "Tenant ID must not be nil",
        ));
    }
    if operation_id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_operation_id",
            "Operation ID must not be nil",
        ));
    }
    let context =
        AdminReconciliationErrorContext::new(tenant.id, auth.user_id, Some(operation_id), action);
    let call = provider_reconciliation_call(&tenant, &auth, request)?;
    let operation = runtime
        .fulfillment_admin_command_port()
        .resolve_provider_operation(
            call,
            ResolveFulfillmentProviderOperationRequest {
                operation_id,
                resolution,
            },
        )
        .await
        .map_err(|error| {
            if error.code == "fulfillment.reconciliation_encoding_failed" {
                map_provider_result_encoding_error(context)
            } else {
                map_reconciliation_port_error(context, error)
            }
        })?;
    if operation.tenant_id != tenant.id
        || operation.id != operation_id
        || operation.fulfillment_id.is_nil()
    {
        return Err(map_reconciliation_port_error(
            context,
            rustok_api::PortError::invariant_violation(
                "fulfillment.reconciliation_projection_invalid",
                "Fulfillment returned an unrelated provider operation",
            ),
        ));
    }
    Ok(Json(operation.into()))
}

#[utoipa::path(
    post,
    path = "/admin/fulfillment-provider-operations/{id}/retry-local",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Provider operation ID")),
    responses(
        (status = 200, description = "Local fulfillment persistence retried", body = crate::dto::FulfillmentResponse),
        (status = 400, description = "Invalid reconciliation request"),
        (status = 401, description = "Authentication is required"),
        (status = 403, description = "fulfillments:manage is required"),
        (status = 404, description = "Fulfillment or provider operation not found"),
        (status = 409, description = "Fulfillment reconciliation is required or conflicts with current state"),
        (status = 503, description = "Reconciliation storage is unavailable")
    )
)]
pub async fn retry_local_persistence(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(operation_id): Path<Uuid>,
) -> HttpResult<Json<crate::dto::FulfillmentResponse>> {
    require_manage_permission(&auth)?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_tenant",
            "Tenant ID must not be nil",
        ));
    }
    if operation_id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_operation_id",
            "Operation ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_RECONCILIATION_BOUNDARY,
        operation = "retry_local_persistence",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        operation_id = %operation_id,
        "retrying local fulfillment persistence"
    );
    let mut context = PortContext::new(
        tenant.id.to_string(),
        auth.port_actor(),
        request_context.locale.clone(),
        request_context.correlation_id.clone(),
    )
    .with_deadline(std::time::Duration::from_secs(30));
    context.claims = auth
        .permissions
        .iter()
        .map(ToString::to_string)
        .chain(auth.scopes.iter().cloned())
        .collect();
    if let Some(channel) = request_context.channel_slug.as_deref() {
        context = context.with_channel(channel);
    }
    let fulfillment =
        FulfillmentReconciliationService::new(runtime.fulfillment_admin_command_port())
            .retry_local_persistence(context, operation_id)
            .await
            .map_err(|error| {
                map_reconciliation_orchestration_error(
                    AdminReconciliationErrorContext::new(
                        tenant.id,
                        auth.user_id,
                        Some(operation_id),
                        "retry_local_persistence",
                    ),
                    error,
                )
            })?;
    Ok(Json(fulfillment))
}

#[utoipa::path(
    post,
    path = "/admin/fulfillment-provider-operations/{id}/retry-create-label",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Provider operation ID")),
    responses(
        (status = 200, description = "Provider label creation retried", body = crate::dto::FulfillmentResponse),
        (status = 400, description = "Invalid reconciliation request"),
        (status = 401, description = "Authentication is required"),
        (status = 403, description = "fulfillments:manage is required"),
        (status = 404, description = "Fulfillment or provider operation not found"),
        (status = 409, description = "Fulfillment reconciliation is required or conflicts with current state"),
        (status = 503, description = "Reconciliation storage is unavailable")
    )
)]
pub async fn retry_create_label(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(operation_id): Path<Uuid>,
) -> HttpResult<Json<crate::dto::FulfillmentResponse>> {
    require_manage_permission(&auth)?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_tenant",
            "Tenant ID must not be nil",
        ));
    }
    if operation_id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_operation_id",
            "Operation ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_RECONCILIATION_BOUNDARY,
        operation = "retry_create_label",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        operation_id = %operation_id,
        "retrying fulfillment create label"
    );
    let mut context = PortContext::new(
        tenant.id.to_string(),
        rustok_api::PortActor::user(auth.user_id.to_string()),
        request_context.locale.as_str(),
        request_context.correlation_id.clone(),
    )
    .with_deadline(std::time::Duration::from_secs(30));
    context.claims = auth
        .permissions
        .iter()
        .map(ToString::to_string)
        .chain(auth.scopes.iter().cloned())
        .collect();
    if let Some(channel) = request_context.channel_slug.as_deref() {
        context = context.with_channel(channel);
    }
    let fulfillment = runtime
        .fulfillment_admin_create_command_port()
        .retry_create_label(context, RetryCreateLabelRequest { operation_id })
        .await
        .map_err(|error| {
            map_reconciliation_port_error(
                AdminReconciliationErrorContext::new(
                    tenant.id,
                    auth.user_id,
                    Some(operation_id),
                    "retry_create_label",
                ),
                error,
            )
        })?;
    Ok(Json(fulfillment))
}

fn map_reconciliation_port_error(
    context: AdminReconciliationErrorContext,
    cause: rustok_api::PortError,
) -> HttpError {
    use rustok_api::PortErrorKind;
    let cause = rustok_fulfillment::error::owner_port_error(&cause);
    let (status, code, message) = match &cause.kind {
        PortErrorKind::Validation => (
            axum::http::StatusCode::BAD_REQUEST,
            "commerce_admin_fulfillment_invalid",
            "Fulfillment request is invalid",
        ),
        PortErrorKind::NotFound => (
            axum::http::StatusCode::NOT_FOUND,
            "commerce_admin_not_found",
            "Commerce resource not found",
        ),
        PortErrorKind::Forbidden => (
            axum::http::StatusCode::FORBIDDEN,
            "commerce_permission_denied",
            "Permission denied",
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout if cause.retryable => (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_fulfillment_storage_unavailable",
            "Fulfillment storage is temporarily unavailable",
        ),
        _ => (
            axum::http::StatusCode::CONFLICT,
            "commerce_admin_fulfillment_reconciliation_required",
            "Fulfillment operation requires reconciliation",
        ),
    };
    let context = AdminReconciliationDiagnosticContext::from(&context);
    tracing::error!(
        owner = ADMIN_RECONCILIATION_FULFILLMENT_OWNER,
        operation = context.operation,
        owner_code_length = cause.code.chars().count(),
        retryable = cause.retryable,
        public_code = code,
        boundary = ADMIN_RECONCILIATION_BOUNDARY,
        "fulfillment reconciliation received a typed owner refusal"
    );
    HttpError::new(status, code, message).with_retryable(cause.retryable)
}

fn map_reconciliation_fulfillment_error(
    context: AdminReconciliationErrorContext,
    error: FulfillmentError,
) -> HttpError {
    let (status, code, message, error_kind) = match &error {
        FulfillmentError::Validation(_) => (
            axum::http::StatusCode::BAD_REQUEST,
            "commerce_admin_fulfillment_invalid",
            "Fulfillment request is invalid",
            "validation",
        ),
        FulfillmentError::ShippingOptionNotFound(_) | FulfillmentError::FulfillmentNotFound(_) => (
            axum::http::StatusCode::NOT_FOUND,
            "commerce_admin_not_found",
            "Commerce resource not found",
            "not_found",
        ),
        FulfillmentError::InvalidTransition { .. }
        | FulfillmentError::ShippingOptionTranslationRevisionConflict(_)
        | FulfillmentError::ProviderResultInvalid(_) => (
            axum::http::StatusCode::CONFLICT,
            "commerce_admin_fulfillment_state_conflict",
            "Fulfillment operation conflicts with the current state",
            "state_conflict",
        ),
        FulfillmentError::OwnerPort(cause) => {
            return map_reconciliation_port_error(context, cause.clone());
        }
        FulfillmentError::Database(_) => (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_fulfillment_storage_unavailable",
            "Fulfillment storage is temporarily unavailable",
            "database",
        ),
    };
    let context = AdminReconciliationDiagnosticContext::from(&context);
    let error = AdminReconciliationDiagnosticError;
    tracing::error!(
        error = ?error,
        owner = ADMIN_RECONCILIATION_FULFILLMENT_OWNER,
        tenant_id = %context.tenant_id,
        actor_id = %context.actor_id,
        provider_operation_id = %context.provider_operation_id,
        operation = %context.operation,
        error_kind,
        public_code = code,
        status = %status,
        boundary = ADMIN_RECONCILIATION_BOUNDARY,
        "commerce admin fulfillment reconciliation owner operation failed"
    );
    HttpError::new(status, code, message)
}

fn map_reconciliation_orchestration_error(
    context: AdminReconciliationErrorContext,
    error: FulfillmentOrchestrationError,
) -> HttpError {
    match error {
        FulfillmentOrchestrationError::Fulfillment(error) => {
            map_reconciliation_fulfillment_error(context, error)
        }
        error => {
            let (status, code, message, error_kind) = match &error {
                FulfillmentOrchestrationError::Owner(cause) => {
                    return map_reconciliation_port_error(context, cause.clone());
                }
                FulfillmentOrchestrationError::OrderNotFound(_) => (
                    axum::http::StatusCode::NOT_FOUND,
                    "commerce_admin_not_found",
                    "Commerce resource not found",
                    "order_not_found",
                ),
                FulfillmentOrchestrationError::Database(_) => (
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    "commerce_admin_fulfillment_storage_unavailable",
                    "Fulfillment storage is temporarily unavailable",
                    "database",
                ),
                FulfillmentOrchestrationError::Validation(_) => (
                    axum::http::StatusCode::BAD_REQUEST,
                    "commerce_admin_fulfillment_invalid",
                    "Fulfillment request is invalid",
                    "validation",
                ),
                FulfillmentOrchestrationError::ProviderAfterPersistence { .. }
                | FulfillmentOrchestrationError::PersistenceAfterProvider { .. } => (
                    axum::http::StatusCode::CONFLICT,
                    "commerce_admin_fulfillment_reconciliation_required",
                    "Fulfillment operation requires reconciliation",
                    "reconciliation_required",
                ),
                FulfillmentOrchestrationError::Fulfillment(_) => (
                    axum::http::StatusCode::BAD_GATEWAY,
                    "commerce_admin_fulfillment_provider_error",
                    "Fulfillment provider error",
                    "provider",
                ),
            };
            let context = AdminReconciliationDiagnosticContext::from(&context);
            let error = AdminReconciliationDiagnosticError;
            tracing::error!(
                error = ?error,
                owner = ADMIN_RECONCILIATION_ORCHESTRATION_OWNER,
                tenant_id = %context.tenant_id,
                actor_id = %context.actor_id,
                provider_operation_id = %context.provider_operation_id,
                operation = %context.operation,
                error_kind,
                public_code = code,
                status = %status,
                boundary = ADMIN_RECONCILIATION_BOUNDARY,
                "commerce admin fulfillment reconciliation orchestration failed"
            );
            HttpError::new(status, code, message)
        }
    }
}

fn map_provider_result_encoding_error(context: AdminReconciliationErrorContext) -> HttpError {
    let status = axum::http::StatusCode::INTERNAL_SERVER_ERROR;
    let code = "commerce_admin_fulfillment_reconciliation_encoding_failed";
    let context = AdminReconciliationDiagnosticContext::from(&context);
    let error = AdminReconciliationDiagnosticError;
    tracing::error!(
        error = ?error,
        owner = ADMIN_RECONCILIATION_ORCHESTRATION_OWNER,
        tenant_id = %context.tenant_id,
        actor_id = %context.actor_id,
        provider_operation_id = %context.provider_operation_id,
        operation = %context.operation,
        error_kind = "encoding",
        public_code = code,
        status = %status,
        boundary = ADMIN_RECONCILIATION_BOUNDARY,
        "commerce admin fulfillment reconciliation provider result encoding failed"
    );
    HttpError::new(
        status,
        code,
        "Fulfillment reconciliation result could not be processed safely",
    )
}

fn provider_reconciliation_call(
    tenant: &TenantContext,
    auth: &AuthContext,
    request: RequestContext,
) -> HttpResult<PortContext> {
    if tenant.id != auth.tenant_id || tenant.id != request.tenant_id {
        return Err(HttpError::forbidden(
            "commerce_permission_denied",
            "Permission denied",
        ));
    }
    let mut call = PortContext::new(
        tenant.id.to_string(),
        auth.port_actor(),
        request.locale,
        request.correlation_id,
    )
    .with_deadline(std::time::Duration::from_secs(30))
    .with_claim(Permission::FULFILLMENTS_MANAGE.to_string());
    if let Some(channel) = request.channel_slug {
        call = call.with_channel(channel);
    }
    Ok(call)
}

fn require_manage_permission(auth: &AuthContext) -> HttpResult<()> {
    super::common::ensure_permissions(
        auth,
        &[Permission::FULFILLMENTS_MANAGE],
        "Permission denied: fulfillments:manage required",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn response_projection_excludes_persistence_payloads() {
        let operation = rustok_fulfillment::ProviderOperationSnapshot {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            fulfillment_id: Uuid::new_v4(),
            operation: "create_label".to_string(),
            provider_id: "carrier".to_string(),
            idempotency_key: "opaque-key".to_string(),
            status: "reconciliation_required".to_string(),
            request_payload: serde_json::json!({
                "metadata": {
                    "sensitive": "request-payload"
                }
            }),
            provider_reference: Some("external-reference".to_string()),
            provider_result: Some(serde_json::json!({
                "tracking_number": "tracking-value",
                "metadata": {
                    "sensitive": "provider-result"
                }
            })),
            error_message: Some(
                "database detail that must not cross the HTTP boundary".to_string(),
            ),
            created_at: Utc::now().into(),
            updated_at: Utc::now().into(),
            provider_completed_at: Some(Utc::now().into()),
            committed_at: None,
        };

        let response: AdminReconciliationProviderOperationResponse =
            FulfillmentReconciliationOperation::from(operation).into();
        let value = serde_json::to_value(response).expect("response projection must serialize");

        for field in [
            "request_payload",
            "provider_result",
            "error_message",
            "tenant_id",
            "idempotency_key",
        ] {
            assert!(
                value.get(field).is_none(),
                "sensitive persistence field {field} must not be exposed"
            );
        }
        assert_eq!(value["provider_reference"], "external-reference");
        assert_eq!(value["provider_result_present"], true);
        assert_eq!(value["error_present"], true);
    }

    #[test]
    fn require_manage_permission_rejects_nil_tenant_or_user() {
        let auth_nil_tenant = AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id: Uuid::nil(),
            permissions: vec![Permission::FULFILLMENTS_MANAGE],
            client_id: None,
            scopes: vec![],
            grant_type: "direct".to_string(),
        };
        let err = require_manage_permission(&auth_nil_tenant).unwrap_err();
        assert_eq!(err.code, "commerce_invalid_tenant");

        let auth_nil_user = AuthContext {
            user_id: Uuid::nil(),
            session_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            permissions: vec![Permission::FULFILLMENTS_MANAGE],
            client_id: None,
            scopes: vec![],
            grant_type: "direct".to_string(),
        };
        let err2 = require_manage_permission(&auth_nil_user).unwrap_err();
        assert_eq!(err2.code, "commerce_invalid_actor");
    }
}
