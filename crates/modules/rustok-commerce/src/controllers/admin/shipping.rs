use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use rustok_api::{
    AuthContext, Permission, PortActor, PortContext, PortError, PortErrorKind, RequestContext,
    TenantContext,
};
use rustok_fulfillment_ports::{
    CreateAdminShippingOptionRequest, DeactivateAdminShippingOptionRequest,
    ListAllShippingOptionProjectionsRequest, ReactivateAdminShippingOptionRequest,
    ReadShippingOptionProjectionRequest, UpdateAdminShippingOptionRequest,
};
use rustok_web::{HttpError, HttpResult};
use uuid::Uuid;

use super::{
    super::CommerceHttpRuntime,
    super::common::{PaginatedResponse, ensure_permissions},
    ListShippingOptionsParams, ListShippingProfilesParams,
};
use crate::{
    CommerceError, ShippingProfileService,
    dto::{
        CreateShippingOptionInput, CreateShippingProfileInput, ListShippingProfilesInput,
        ShippingOptionResponse, ShippingProfileResponse, UpdateShippingOptionInput,
        UpdateShippingProfileInput,
    },
};

const ADMIN_SHIPPING_OPTION_OWNER: &str = "rustok_fulfillment.admin_shipping_options";
const ADMIN_SHIPPING_BOUNDARY: &str = "commerce_admin_shipping_http";

struct AdminShippingOptionErrorContext {
    tenant_id: Uuid,
    shipping_option_id: Option<Uuid>,
    operation: &'static str,
}

impl AdminShippingOptionErrorContext {
    fn new(tenant_id: Uuid, shipping_option_id: Option<Uuid>, operation: &'static str) -> Self {
        Self {
            tenant_id,
            shipping_option_id,
            operation,
        }
    }
}

struct AdminShippingOptionDiagnosticContext {
    tenant_id: &'static str,
    shipping_option_id: &'static str,
    operation: &'static str,
}

impl From<&AdminShippingOptionErrorContext> for AdminShippingOptionDiagnosticContext {
    fn from(context: &AdminShippingOptionErrorContext) -> Self {
        Self {
            tenant_id: uuid_shape(context.tenant_id),
            shipping_option_id: optional_uuid_shape(context.shipping_option_id),
            operation: context.operation,
        }
    }
}

struct AdminShippingOptionPortDiagnosticContext {
    correlation_id: &'static str,
    actor: &'static str,
    channel: &'static str,
    locale: usize,
    deadline_ms: Option<u64>,
}

impl From<&PortContext> for AdminShippingOptionPortDiagnosticContext {
    fn from(context: &PortContext) -> Self {
        Self {
            correlation_id: text_presence_shape(context.correlation_id.as_str()),
            actor: text_presence_shape(context.actor.id.as_str()),
            channel: optional_text_presence_shape(context.channel.as_deref()),
            locale: context.locale.len(),
            deadline_ms: context.deadline_ms,
        }
    }
}

struct AdminShippingDiagnosticError;

impl std::fmt::Debug for AdminShippingDiagnosticError {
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

fn text_presence_shape(value: &str) -> &'static str {
    if value.is_empty() {
        "empty"
    } else {
        "present_non_empty"
    }
}

fn optional_text_presence_shape(value: Option<&str>) -> &'static str {
    match value {
        None => "absent",
        Some("") => "present_empty",
        Some(_) => "present_non_empty",
    }
}

fn map_shipping_profile_error(error: CommerceError) -> HttpError {
    let (status, code, message, error_kind) = match &error {
        CommerceError::ShippingProfileNotFound(_) => (
            StatusCode::NOT_FOUND,
            "commerce_admin_not_found",
            "Commerce resource not found",
            "not_found",
        ),
        CommerceError::DuplicateShippingProfileSlug(_) => (
            StatusCode::CONFLICT,
            "commerce_admin_shipping_profile_conflict",
            "A shipping profile with this slug already exists",
            "duplicate_slug",
        ),
        CommerceError::Validation(_) => (
            StatusCode::BAD_REQUEST,
            "commerce_admin_shipping_profile_invalid",
            "Shipping profile request is invalid",
            "validation",
        ),
        CommerceError::Database(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_shipping_profile_storage_unavailable",
            "Shipping profile storage is temporarily unavailable",
            "database",
        ),
        CommerceError::ProductNotFound(_)
        | CommerceError::VariantNotFound(_)
        | CommerceError::DuplicateHandle { .. }
        | CommerceError::DuplicateSku(_)
        | CommerceError::InvalidPrice(_)
        | CommerceError::InsufficientInventory { .. }
        | CommerceError::InvalidOptionCombination
        | CommerceError::NoVariants
        | CommerceError::CannotDeletePublished
        | CommerceError::Rich(_)
        | CommerceError::Core(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "commerce_admin_shipping_profile_failed",
            "Shipping profile operation could not be completed safely",
            "unexpected_commerce_error",
        ),
    };
    let error = AdminShippingDiagnosticError;
    tracing::error!(
        error = ?error,
        owner = "rustok_commerce.shipping_profile",
        error_kind,
        public_code = code,
        status = %status,
        boundary = ADMIN_SHIPPING_BOUNDARY,
        "commerce admin shipping profile operation failed"
    );
    HttpError::new(status, code, message)
}

fn require_idempotency_key(headers: &HeaderMap) -> HttpResult<String> {
    let admission = match headers.get("Idempotency-Key").map(|header| header.to_str()) {
        None => Err((
            "absent",
            "commerce_admin_idempotency_key_required",
            "Idempotency-Key header is required for this write operation",
        )),
        Some(Err(_)) => Err((
            "invalid_encoding",
            "commerce_admin_idempotency_key_invalid",
            "Idempotency-Key header is invalid",
        )),
        Some(Ok(raw)) => {
            let value = raw.trim();
            if value.is_empty() || value.len() > 191 {
                Err((
                    "invalid_length",
                    "commerce_admin_idempotency_key_invalid",
                    "Idempotency-Key header must contain 1 to 191 bytes",
                ))
            } else {
                Ok(value.to_string())
            }
        }
    };

    match admission {
        Ok(value) => Ok(value),
        Err((key_state, code, message)) => {
            tracing::error!(
                boundary = ADMIN_SHIPPING_BOUNDARY,
                admission = "idempotency_key",
                key_state,
                public_code = code,
                "commerce admin shipping write admission rejected"
            );
            Err(HttpError::new(StatusCode::BAD_REQUEST, code, message))
        }
    }
}

fn admin_shipping_option_read_port_context(
    tenant_id: Uuid,
    auth: &AuthContext,
    request_context: &RequestContext,
    shipping_option_id: Option<Uuid>,
    operation: &'static str,
) -> PortContext {
    let resource_id = shipping_option_id.unwrap_or(tenant_id);
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(auth.user_id.to_string()),
        request_context.locale.as_str(),
        format!("commerce-admin-shipping-option:{operation}:{resource_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    match request_context.channel_slug.as_deref() {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

fn admin_shipping_option_command_port_context(
    tenant_id: Uuid,
    auth: &AuthContext,
    request_context: &RequestContext,
    shipping_option_id: Option<Uuid>,
    operation: &'static str,
    idempotency_key: String,
) -> HttpResult<PortContext> {
    if auth.tenant_id != tenant_id || request_context.tenant_id != tenant_id {
        return Err(HttpError::forbidden(
            "commerce_permission_denied",
            "Shipping option command must use the authenticated tenant".to_string(),
        ));
    }
    // Each route already checked the effective permission for its operation.
    let permission = if shipping_option_id.is_some() {
        Permission::FULFILLMENTS_UPDATE
    } else {
        Permission::FULFILLMENTS_CREATE
    };
    let mut context = admin_shipping_option_read_port_context(
        tenant_id,
        auth,
        request_context,
        shipping_option_id,
        operation,
    )
    .with_idempotency_key(idempotency_key)
    .with_claim(permission.to_string());
    context.actor = auth.port_actor();
    Ok(context)
}

/// Typed HTTP policy for a shipping-option owner failure.
///
/// `retryable` is captured so the typed policy is the complete owner-failure contract; the
/// bounded event and the HTTP envelope forward the owner-reported flag directly.
struct AdminShippingOptionHttpPolicy {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    error_kind: &'static str,
    retryable: bool,
}

fn map_admin_shipping_option_port_error(
    context: AdminShippingOptionErrorContext,
    port_context: &PortContext,
    owner_operation: &'static str,
    error: PortError,
) -> HttpError {
    let AdminShippingOptionHttpPolicy {
        status,
        code,
        message,
        error_kind,
        retryable,
    } = match &error.kind {
        PortErrorKind::Validation => AdminShippingOptionHttpPolicy {
            status: StatusCode::BAD_REQUEST,
            code: "commerce_admin_fulfillment_invalid",
            message: "Fulfillment request is invalid",
            error_kind: "validation",
            retryable: error.retryable,
        },
        PortErrorKind::NotFound => AdminShippingOptionHttpPolicy {
            status: StatusCode::NOT_FOUND,
            code: "commerce_admin_not_found",
            message: "Commerce resource not found",
            error_kind: "not_found",
            retryable: error.retryable,
        },
        PortErrorKind::Conflict => AdminShippingOptionHttpPolicy {
            status: StatusCode::CONFLICT,
            code: "commerce_admin_fulfillment_state_conflict",
            message: "Fulfillment operation conflicts with the current state",
            error_kind: "state_conflict",
            retryable: error.retryable,
        },
        PortErrorKind::Forbidden => AdminShippingOptionHttpPolicy {
            status: StatusCode::UNAUTHORIZED,
            code: "commerce_permission_denied",
            message: "Permission denied",
            error_kind: "forbidden",
            retryable: error.retryable,
        },
        PortErrorKind::Unavailable | PortErrorKind::Timeout => AdminShippingOptionHttpPolicy {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "commerce_admin_fulfillment_storage_unavailable",
            message: "Fulfillment storage is temporarily unavailable",
            error_kind: "unavailable",
            retryable: error.retryable,
        },
        PortErrorKind::InvariantViolation => AdminShippingOptionHttpPolicy {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "commerce_admin_fulfillment_failed",
            message: "Fulfillment operation could not be completed safely",
            error_kind: "invariant_violation",
            retryable: error.retryable,
        },
    };
    let context = AdminShippingOptionDiagnosticContext::from(&context);
    let port_context = AdminShippingOptionPortDiagnosticContext::from(port_context);
    let owner_code_length = error.code.chars().count();
    tracing::error!(
        owner = ADMIN_SHIPPING_OPTION_OWNER,
        owner_operation,
        correlation_id = %port_context.correlation_id,
        tenant_id = %context.tenant_id,
        shipping_option_id = ?context.shipping_option_id,
        operation = %context.operation,
        actor = ?port_context.actor,
        channel = ?port_context.channel,
        locale = %port_context.locale,
        deadline_ms = ?port_context.deadline_ms,
        owner_code_length,
        retryable = error.retryable,
        error_kind,
        public_code = code,
        status = %status,
        boundary = ADMIN_SHIPPING_BOUNDARY,
        "commerce admin shipping option owner call failed with bounded diagnostics"
    );
    HttpError::new(status, code, message).with_retryable(retryable)
}

async fn validate_shipping_option_profile_inputs(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    allowed_shipping_profile_slugs: Option<&[String]>,
) -> HttpResult<()> {
    let Some(slugs) = allowed_shipping_profile_slugs else {
        return Ok(());
    };

    ShippingProfileService::new(db.clone())
        .ensure_shipping_profile_slugs_exist(tenant_id, slugs.iter())
        .await
        .map_err(map_shipping_profile_error)?;

    Ok(())
}

/// List admin shipping profiles
#[utoipa::path(
    get,
    path = "/admin/shipping-profiles",
    tag = "admin",
    params(ListShippingProfilesParams),
    responses(
        (status = 200, description = "Shipping profiles", body = PaginatedResponse<ShippingProfileResponse>),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden")
    )
)]
pub async fn list_shipping_profiles(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Query(params): Query<ListShippingProfilesParams>,
) -> HttpResult<Json<PaginatedResponse<ShippingProfileResponse>>> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_READ],
        "Permission denied: fulfillments:read required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "list_shipping_profiles",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        "handling list_shipping_profiles"
    );

    let pagination = params.pagination.unwrap_or_default();
    let (items, total) = ShippingProfileService::new(runtime.db_clone())
        .list_shipping_profiles(
            tenant.id,
            ListShippingProfilesInput {
                page: pagination.page,
                per_page: pagination.limit(),
                active: params.active,
                search: params.search,
                locale: Some(request_context.locale.clone()),
            },
            Some(request_context.locale.as_str()),
            Some(tenant.default_locale.as_str()),
        )
        .await
        .map_err(map_shipping_profile_error)?;

    Ok(Json(PaginatedResponse {
        data: items,
        meta: super::super::common::PaginationMeta::new(pagination.page, pagination.limit(), total),
    }))
}

/// Create admin shipping profile
#[utoipa::path(
    post,
    path = "/admin/shipping-profiles",
    tag = "admin",
    request_body = CreateShippingProfileInput,
    responses(
        (status = 201, description = "Shipping profile created successfully", body = ShippingProfileResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden")
    )
)]
pub async fn create_shipping_profile(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Json(input): Json<CreateShippingProfileInput>,
) -> HttpResult<(StatusCode, Json<ShippingProfileResponse>)> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_CREATE],
        "Permission denied: fulfillments:create required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "create_shipping_profile",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        "handling create_shipping_profile"
    );

    let profile = ShippingProfileService::new(runtime.db_clone())
        .create_shipping_profile(tenant.id, input)
        .await
        .map_err(map_shipping_profile_error)?;

    Ok((StatusCode::CREATED, Json(profile)))
}

/// Show admin shipping profile
#[utoipa::path(
    get,
    path = "/admin/shipping-profiles/{id}",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Shipping profile ID")),
    responses(
        (status = 200, description = "Shipping profile details", body = ShippingProfileResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Shipping profile not found")
    )
)]
pub async fn show_shipping_profile(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<ShippingProfileResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_READ],
        "Permission denied: fulfillments:read required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_shipping_profile_id",
            "Shipping profile ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "show_shipping_profile",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        profile_id = %id,
        "handling show_shipping_profile"
    );

    let profile = ShippingProfileService::new(runtime.db_clone())
        .get_shipping_profile(
            tenant.id,
            id,
            Some(request_context.locale.as_str()),
            Some(tenant.default_locale.as_str()),
        )
        .await
        .map_err(map_shipping_profile_error)?;

    Ok(Json(profile))
}

/// Update admin shipping profile
#[utoipa::path(
    post,
    path = "/admin/shipping-profiles/{id}",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Shipping profile ID")),
    request_body = UpdateShippingProfileInput,
    responses(
        (status = 200, description = "Shipping profile updated successfully", body = ShippingProfileResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Shipping profile not found")
    )
)]
pub async fn update_shipping_profile(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<UpdateShippingProfileInput>,
) -> HttpResult<Json<ShippingProfileResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_UPDATE],
        "Permission denied: fulfillments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_shipping_profile_id",
            "Shipping profile ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "update_shipping_profile",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        profile_id = %id,
        "handling update_shipping_profile"
    );

    let profile = ShippingProfileService::new(runtime.db_clone())
        .update_shipping_profile(tenant.id, id, input)
        .await
        .map_err(map_shipping_profile_error)?;

    Ok(Json(profile))
}

/// Deactivate admin shipping profile
#[utoipa::path(
    post,
    path = "/admin/shipping-profiles/{id}/deactivate",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Shipping profile ID")),
    responses(
        (status = 200, description = "Shipping profile deactivated successfully", body = ShippingProfileResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Shipping profile not found")
    )
)]
pub async fn deactivate_shipping_profile(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<ShippingProfileResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_UPDATE],
        "Permission denied: fulfillments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_shipping_profile_id",
            "Shipping profile ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "deactivate_shipping_profile",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        profile_id = %id,
        "handling deactivate_shipping_profile"
    );

    let profile = ShippingProfileService::new(runtime.db_clone())
        .deactivate_shipping_profile(tenant.id, id)
        .await
        .map_err(map_shipping_profile_error)?;

    Ok(Json(profile))
}

/// Reactivate admin shipping profile
#[utoipa::path(
    post,
    path = "/admin/shipping-profiles/{id}/reactivate",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Shipping profile ID")),
    responses(
        (status = 200, description = "Shipping profile reactivated successfully", body = ShippingProfileResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Shipping profile not found")
    )
)]
pub async fn reactivate_shipping_profile(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<ShippingProfileResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_UPDATE],
        "Permission denied: fulfillments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_shipping_profile_id",
            "Shipping profile ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "reactivate_shipping_profile",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        profile_id = %id,
        "handling reactivate_shipping_profile"
    );

    let profile = ShippingProfileService::new(runtime.db_clone())
        .reactivate_shipping_profile(tenant.id, id)
        .await
        .map_err(map_shipping_profile_error)?;

    Ok(Json(profile))
}

/// List admin shipping options
#[utoipa::path(
    get,
    path = "/admin/shipping-options",
    tag = "admin",
    params(ListShippingOptionsParams),
    responses(
        (status = 200, description = "Shipping options", body = PaginatedResponse<ShippingOptionResponse>),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden")
    )
)]
pub async fn list_shipping_options(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Query(params): Query<ListShippingOptionsParams>,
) -> HttpResult<Json<PaginatedResponse<ShippingOptionResponse>>> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_READ],
        "Permission denied: fulfillments:read required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "list_shipping_options",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        "handling list_shipping_options"
    );

    let pagination = params.pagination.unwrap_or_default();
    let read_context = admin_shipping_option_read_port_context(
        tenant.id,
        &auth,
        &request_context,
        None,
        "list_shipping_options",
    );
    let mut items = runtime
        .shipping_option_admin_read_port()
        .list_all_shipping_option_projections(
            read_context.clone(),
            ListAllShippingOptionProjectionsRequest {
                requested_locale: Some(request_context.locale.clone()),
                tenant_default_locale: Some(tenant.default_locale.clone()),
            },
        )
        .await
        .map_err(|error| {
            map_admin_shipping_option_port_error(
                AdminShippingOptionErrorContext::new(tenant.id, None, "list_shipping_options"),
                &read_context,
                "list_all_shipping_option_projections",
                error,
            )
        })?;
    if let Some(active) = params.active {
        items.retain(|option| option.active == active);
    }
    if let Some(currency_code) = params.currency_code.as_deref() {
        items.retain(|option| option.currency_code.eq_ignore_ascii_case(currency_code));
    }
    if let Some(provider_id) = params.provider_id.as_deref() {
        items.retain(|option| option.provider_id.eq_ignore_ascii_case(provider_id));
    }
    if let Some(search) = params.search.as_deref() {
        let search = search.trim().to_ascii_lowercase();
        if !search.is_empty() {
            items.retain(|option| option.name.to_ascii_lowercase().contains(&search));
        }
    }
    let total = items.len() as u64;
    let data = items
        .into_iter()
        .skip(pagination.offset() as usize)
        .take(pagination.limit() as usize)
        .collect();

    Ok(Json(PaginatedResponse {
        data,
        meta: super::super::common::PaginationMeta::new(pagination.page, pagination.limit(), total),
    }))
}

/// Create admin shipping option
#[utoipa::path(
    post,
    path = "/admin/shipping-options",
    tag = "admin",
    params(("Idempotency-Key" = String, Header, description = "Caller-owned idempotency key")),
    request_body = CreateShippingOptionInput,
    responses(
        (status = 201, description = "Shipping option created successfully", body = ShippingOptionResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden")
    )
)]
pub async fn create_shipping_option(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    headers: HeaderMap,
    Json(input): Json<CreateShippingOptionInput>,
) -> HttpResult<(StatusCode, Json<ShippingOptionResponse>)> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_CREATE],
        "Permission denied: fulfillments:create required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "create_shipping_option",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        "handling create_shipping_option"
    );

    validate_shipping_option_profile_inputs(
        runtime.db(),
        tenant.id,
        input.allowed_shipping_profile_slugs.as_deref(),
    )
    .await?;

    let request = CreateAdminShippingOptionRequest { input };
    // Caller-owned Idempotency-Key admission; the OpenAPI route documents the same header.
    let idempotency_key = require_idempotency_key(&headers)?;
    let command_context = admin_shipping_option_command_port_context(
        tenant.id,
        &auth,
        &request_context,
        None,
        "create_shipping_option",
        idempotency_key,
    )?;
    let option = runtime
        .shipping_option_admin_command_port()
        .create_shipping_option(command_context.clone(), request)
        .await
        .map_err(|error| {
            map_admin_shipping_option_port_error(
                AdminShippingOptionErrorContext::new(tenant.id, None, "create_shipping_option"),
                &command_context,
                "create_admin_shipping_option",
                error,
            )
        })?;

    Ok((StatusCode::CREATED, Json(option)))
}

/// Show admin shipping option
#[utoipa::path(
    get,
    path = "/admin/shipping-options/{id}",
    tag = "admin",
    params(("id" = Uuid, Path, description = "Shipping option ID")),
    responses(
        (status = 200, description = "Shipping option details", body = ShippingOptionResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Shipping option not found")
    )
)]
pub async fn show_shipping_option(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<ShippingOptionResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_READ],
        "Permission denied: fulfillments:read required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_shipping_option_id",
            "Shipping option ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "show_shipping_option",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        option_id = %id,
        "handling show_shipping_option"
    );

    let read_context = admin_shipping_option_read_port_context(
        tenant.id,
        &auth,
        &request_context,
        Some(id),
        "get_shipping_option",
    );
    let option = runtime
        .shipping_option_read_port()
        .read_shipping_option_projection(
            read_context.clone(),
            ReadShippingOptionProjectionRequest {
                shipping_option_id: id,
                requested_locale: Some(request_context.locale.clone()),
                tenant_default_locale: Some(tenant.default_locale.clone()),
            },
        )
        .await
        .map_err(|error| {
            map_admin_shipping_option_port_error(
                AdminShippingOptionErrorContext::new(tenant.id, Some(id), "get_shipping_option"),
                &read_context,
                "read_shipping_option_projection",
                error,
            )
        })?;

    Ok(Json(option))
}

/// Update admin shipping option
#[utoipa::path(
    post,
    path = "/admin/shipping-options/{id}",
    tag = "admin",
    params(
        ("id" = Uuid, Path, description = "Shipping option ID"),
        ("Idempotency-Key" = String, Header, description = "Caller-owned idempotency key")
    ),
    request_body = UpdateShippingOptionInput,
    responses(
        (status = 200, description = "Shipping option updated successfully", body = ShippingOptionResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Shipping option not found")
    )
)]
pub async fn update_shipping_option(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<UpdateShippingOptionInput>,
) -> HttpResult<Json<ShippingOptionResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_UPDATE],
        "Permission denied: fulfillments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_shipping_option_id",
            "Shipping option ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "update_shipping_option",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        option_id = %id,
        "handling update_shipping_option"
    );

    validate_shipping_option_profile_inputs(
        runtime.db(),
        tenant.id,
        input.allowed_shipping_profile_slugs.as_deref(),
    )
    .await?;

    let request = UpdateAdminShippingOptionRequest {
        shipping_option_id: id,
        input,
    };
    // Caller-owned Idempotency-Key admission; the OpenAPI route documents the same header.
    let idempotency_key = require_idempotency_key(&headers)?;
    let command_context = admin_shipping_option_command_port_context(
        tenant.id,
        &auth,
        &request_context,
        Some(id),
        "update_shipping_option",
        idempotency_key,
    )?;
    let option = runtime
        .shipping_option_admin_command_port()
        .update_shipping_option(command_context.clone(), request)
        .await
        .map_err(|error| {
            map_admin_shipping_option_port_error(
                AdminShippingOptionErrorContext::new(tenant.id, Some(id), "update_shipping_option"),
                &command_context,
                "update_admin_shipping_option",
                error,
            )
        })?;

    Ok(Json(option))
}

/// Deactivate admin shipping option
#[utoipa::path(
    post,
    path = "/admin/shipping-options/{id}/deactivate",
    tag = "admin",
    params(
        ("id" = Uuid, Path, description = "Shipping option ID"),
        ("Idempotency-Key" = String, Header, description = "Caller-owned idempotency key")
    ),
    responses(
        (status = 200, description = "Shipping option deactivated successfully", body = ShippingOptionResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Shipping option not found")
    )
)]
pub async fn deactivate_shipping_option(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<ShippingOptionResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_UPDATE],
        "Permission denied: fulfillments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_shipping_option_id",
            "Shipping option ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "deactivate_shipping_option",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        option_id = %id,
        "handling deactivate_shipping_option"
    );

    let request = DeactivateAdminShippingOptionRequest {
        shipping_option_id: id,
    };
    // Caller-owned Idempotency-Key admission; the OpenAPI route documents the same header.
    let idempotency_key = require_idempotency_key(&headers)?;
    let command_context = admin_shipping_option_command_port_context(
        tenant.id,
        &auth,
        &request_context,
        Some(id),
        "deactivate_shipping_option",
        idempotency_key,
    )?;
    let option = runtime
        .shipping_option_admin_command_port()
        .deactivate_shipping_option(command_context.clone(), request)
        .await
        .map_err(|error| {
            map_admin_shipping_option_port_error(
                AdminShippingOptionErrorContext::new(
                    tenant.id,
                    Some(id),
                    "deactivate_shipping_option",
                ),
                &command_context,
                "deactivate_admin_shipping_option",
                error,
            )
        })?;

    Ok(Json(option))
}

/// Reactivate admin shipping option
#[utoipa::path(
    post,
    path = "/admin/shipping-options/{id}/reactivate",
    tag = "admin",
    params(
        ("id" = Uuid, Path, description = "Shipping option ID"),
        ("Idempotency-Key" = String, Header, description = "Caller-owned idempotency key")
    ),
    responses(
        (status = 200, description = "Shipping option reactivated successfully", body = ShippingOptionResponse),
        (status = 401, description = "Unauthorized"), (status = 403, description = "Forbidden"),
        (status = 404, description = "Shipping option not found")
    )
)]
pub async fn reactivate_shipping_option(
    State(runtime): State<CommerceHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<ShippingOptionResponse>> {
    ensure_permissions(
        &auth,
        &[Permission::FULFILLMENTS_UPDATE],
        "Permission denied: fulfillments:update required",
    )?;
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_shipping_option_id",
            "Shipping option ID must not be nil",
        ));
    }
    tracing::debug!(
        boundary = ADMIN_SHIPPING_BOUNDARY,
        operation = "reactivate_shipping_option",
        tenant_id = %tenant.id,
        actor_id = %auth.user_id,
        option_id = %id,
        "handling reactivate_shipping_option"
    );

    let request = ReactivateAdminShippingOptionRequest {
        shipping_option_id: id,
    };
    // Caller-owned Idempotency-Key admission; the OpenAPI route documents the same header.
    let idempotency_key = require_idempotency_key(&headers)?;
    let command_context = admin_shipping_option_command_port_context(
        tenant.id,
        &auth,
        &request_context,
        Some(id),
        "reactivate_shipping_option",
        idempotency_key,
    )?;
    let option = runtime
        .shipping_option_admin_command_port()
        .reactivate_shipping_option(command_context.clone(), request)
        .await
        .map_err(|error| {
            map_admin_shipping_option_port_error(
                AdminShippingOptionErrorContext::new(
                    tenant.id,
                    Some(id),
                    "reactivate_shipping_option",
                ),
                &command_context,
                "reactivate_admin_shipping_option",
                error,
            )
        })?;

    Ok(Json(option))
}
