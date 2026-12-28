use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use rustok_api::{AuthContext, Permission, TenantContext};
use rustok_web::{HttpError, HttpResult};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{
    CommerceHttpRuntime,
    common::{PaginatedResponse, PaginationMeta, PaginationParams, ensure_permissions},
};
use crate::PostOrderOrchestrationError;
use crate::dto::OrderReturnResponse;
use crate::services::{ListReturnCompletionOperationsInput, ReturnCompletionOperationResponse};

const RETURN_COMPLETION_OPERATOR_OWNER: &str = "rustok_commerce.return_completion_operation";
const RETURN_COMPLETION_OPERATOR_BOUNDARY: &str = "commerce_admin_return_completion_operation_http";

type ReturnCompletionOperatorHttpPolicy = (StatusCode, &'static str, &'static str, &'static str);

#[derive(Clone, Copy)]
struct ReturnCompletionOperatorErrorContext {
    tenant_id: Uuid,
    actor_id: Uuid,
    operation_id: Option<Uuid>,
    operation: &'static str,
}

impl ReturnCompletionOperatorErrorContext {
    fn new(
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Option<Uuid>,
        operation: &'static str,
    ) -> Self {
        Self {
            tenant_id,
            actor_id,
            operation_id,
            operation,
        }
    }
}

struct ReturnCompletionOperatorDiagnosticContext {
    tenant_id: &'static str,
    actor_id: &'static str,
    operation_id: &'static str,
    operation: &'static str,
}

impl From<&ReturnCompletionOperatorErrorContext> for ReturnCompletionOperatorDiagnosticContext {
    fn from(context: &ReturnCompletionOperatorErrorContext) -> Self {
        Self {
            tenant_id: uuid_shape(context.tenant_id),
            actor_id: uuid_shape(context.actor_id),
            operation_id: optional_uuid_shape(context.operation_id),
            operation: context.operation,
        }
    }
}

struct ReturnCompletionOperatorDiagnosticError;

impl std::fmt::Debug for ReturnCompletionOperatorDiagnosticError {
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

#[derive(Clone, Debug, Default, Deserialize, ToSchema, IntoParams)]
pub struct AdminListReturnCompletionOperationsParams {
    #[serde(flatten)]
    pub pagination: Option<PaginationParams>,
    pub status: Option<String>,
}

pub fn axum_router() -> axum::Router<CommerceHttpRuntime> {
    axum::Router::new()
        .route("/", axum::routing::get(list_return_completion_operations))
        .route(
            "/{id}",
            axum::routing::get(show_return_completion_operation),
        )
        .route(
            "/{id}/retry",
            axum::routing::post(retry_return_completion_operation),
        )
}

#[utoipa::path(
    get,
    path = "/admin/return-completion-operations",
    tag = "admin",
    params(AdminListReturnCompletionOperationsParams),
    responses(
        (status = 200, description = "Return completion operations", body = PaginatedResponse<ReturnCompletionOperationResponse>),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "orders:read is required")
    )
)]
pub async fn list_return_completion_operations(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Query(params): Query<AdminListReturnCompletionOperationsParams>,
) -> HttpResult<Json<PaginatedResponse<ReturnCompletionOperationResponse>>> {
    ensure_permissions(
        &auth,
        &[Permission::ORDERS_READ],
        "Permission denied: orders:read required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_tenant",
            "Tenant ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = RETURN_COMPLETION_OPERATOR_BOUNDARY,
        operation = "list_return_completion_operations",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        "listing return completion operations"
    );
    let pagination = params.pagination.unwrap_or_default();
    let (items, total) = runtime
        .return_completion_orchestration()
        .list_operations(
            tenant.id,
            ListReturnCompletionOperationsInput {
                page: pagination.page,
                per_page: pagination.limit(),
                status: params.status,
            },
        )
        .await
        .map_err(|error| {
            map_operator_error(
                ReturnCompletionOperatorErrorContext::new(
                    tenant.id,
                    auth.user_id,
                    None,
                    "list_return_completion_operations",
                ),
                error,
            )
        })?;

    Ok(Json(PaginatedResponse {
        data: items,
        meta: PaginationMeta::new(pagination.page, pagination.limit(), total),
    }))
}

#[utoipa::path(
    get,
    path = "/admin/return-completion-operations/{id}",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Return completion operation ID")),
    responses(
        (status = 200, description = "Return completion operation", body = ReturnCompletionOperationResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "orders:read is required"),
        (status = 404, description = "Return completion operation not found")
    )
)]
pub async fn show_return_completion_operation(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<ReturnCompletionOperationResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::ORDERS_READ],
        "Permission denied: orders:read required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_tenant",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_id",
            "Return completion operation ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = RETURN_COMPLETION_OPERATOR_BOUNDARY,
        operation = "show_return_completion_operation",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        operation_id = %id,
        "showing return completion operation"
    );
    let operation = runtime
        .return_completion_orchestration()
        .get_operation(tenant.id, id)
        .await
        .map_err(|error| {
            map_operator_error(
                ReturnCompletionOperatorErrorContext::new(
                    tenant.id,
                    auth.user_id,
                    Some(id),
                    "show_return_completion_operation",
                ),
                error,
            )
        })?;
    Ok(Json(operation))
}

#[utoipa::path(
    post,
    path = "/admin/return-completion-operations/{id}/retry",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Return completion operation ID")),
    responses(
        (status = 200, description = "Return completion retried", body = OrderReturnResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "orders:manage and payments:manage are required"),
        (status = 404, description = "Return completion operation not found"),
        (status = 409, description = "Operation is leased or requires reconciliation"),
        (status = 503, description = "Recovery storage or provider is unavailable")
    )
)]
pub async fn retry_return_completion_operation(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<OrderReturnResponse>> {
    ensure_all_permissions(
        &auth,
        &[Permission::ORDERS_MANAGE, Permission::PAYMENTS_MANAGE],
        "Permission denied: orders:manage and payments:manage required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_tenant",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "commerce_invalid_id",
            "Return completion operation ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = RETURN_COMPLETION_OPERATOR_BOUNDARY,
        operation = "retry_return_completion_operation",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        operation_id = %id,
        "retrying return completion operation"
    );
    let order_return = runtime
        .return_completion_orchestration()
        .retry_operation(tenant.id, auth.user_id, id)
        .await
        .map_err(|error| {
            map_operator_error(
                ReturnCompletionOperatorErrorContext::new(
                    tenant.id,
                    auth.user_id,
                    Some(id),
                    "retry_return_completion_operation",
                ),
                error,
            )
        })?;
    Ok(Json(order_return))
}

fn ensure_all_permissions(
    auth: &AuthContext,
    permissions: &[Permission],
    message: &str,
) -> HttpResult<()> {
    for permission in permissions {
        ensure_permissions(auth, &[*permission], message)?;
    }
    Ok(())
}

fn return_completion_operator_policy(
    error: &PostOrderOrchestrationError,
) -> Option<ReturnCompletionOperatorHttpPolicy> {
    match error {
        PostOrderOrchestrationError::Validation(message) if message.contains("was not found") => {
            Some((
                StatusCode::NOT_FOUND,
                "return_completion_operation_not_found",
                "Return completion operation not found",
                "not_found",
            ))
        }
        PostOrderOrchestrationError::Validation(message)
            if message.contains("currently leased")
                || message.contains("requires reconciliation")
                || message.contains("terminally failed")
                || message.contains("already completed")
                || message.contains("different completion command")
                || message.contains("already bound to another command")
                || message.contains("command hash does not match") =>
        {
            Some((
                StatusCode::CONFLICT,
                "return_completion_operation_conflict",
                "Return completion operation conflicts with the current state",
                "conflict",
            ))
        }
        PostOrderOrchestrationError::OwnerPort { owner, error }
            if *owner == "rustok_commerce.return_completion_operation"
                && error.code == "commerce.return_completion_operation_storage_unavailable" =>
        {
            Some((
                StatusCode::SERVICE_UNAVAILABLE,
                "return_completion_storage_unavailable",
                "Return completion recovery storage is unavailable",
                "storage_unavailable",
            ))
        }
        _ => None,
    }
}

fn map_operator_error(
    context: ReturnCompletionOperatorErrorContext,
    error: PostOrderOrchestrationError,
) -> HttpError {
    let Some((status, code, message, error_kind)) = return_completion_operator_policy(&error)
    else {
        return super::admin::map_post_order_orchestration_error(error);
    };
    let context = ReturnCompletionOperatorDiagnosticContext::from(&context);
    let error = ReturnCompletionOperatorDiagnosticError;
    tracing::error!(
        error = ?error,
        owner = RETURN_COMPLETION_OPERATOR_OWNER,
        source_owner = "rustok_commerce.post_order_orchestration",
        tenant_id = %context.tenant_id,
        actor_id = %context.actor_id,
        operation_id = ?context.operation_id,
        operation = %context.operation,
        error_kind,
        public_code = code,
        status = %status,
        boundary = RETURN_COMPLETION_OPERATOR_BOUNDARY,
        "commerce admin return completion operation failed"
    );
    HttpError::new(status, code, message)
}

#[cfg(test)]
mod permission_tests {
    use super::*;

    fn auth_with(permissions: Vec<Permission>) -> AuthContext {
        AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            permissions,
            client_id: None,
            scopes: vec![],
            grant_type: "direct".to_string(),
        }
    }

    #[test]
    fn retry_requires_both_orders_and_payments_manage_permissions() {
        let message = "Permission denied: orders:manage and payments:manage required";

        let only_orders = auth_with(vec![Permission::ORDERS_MANAGE]);
        let only_orders_error = ensure_all_permissions(
            &only_orders,
            &[Permission::ORDERS_MANAGE, Permission::PAYMENTS_MANAGE],
            message,
        )
        .expect_err("orders:manage alone must not authorize the retry");

        assert_eq!(only_orders_error.status, axum::http::StatusCode::FORBIDDEN);

        let only_payments = auth_with(vec![Permission::PAYMENTS_MANAGE]);
        let only_payments_error = ensure_all_permissions(
            &only_payments,
            &[Permission::ORDERS_MANAGE, Permission::PAYMENTS_MANAGE],
            message,
        )
        .expect_err("payments:manage alone must not authorize the retry");

        assert_eq!(
            only_payments_error.status,
            axum::http::StatusCode::FORBIDDEN
        );

        let both = auth_with(vec![Permission::ORDERS_MANAGE, Permission::PAYMENTS_MANAGE]);
        assert!(
            ensure_all_permissions(
                &both,
                &[Permission::ORDERS_MANAGE, Permission::PAYMENTS_MANAGE],
                message
            )
            .is_ok()
        );
    }
}
