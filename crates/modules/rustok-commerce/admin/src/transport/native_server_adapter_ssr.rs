use leptos::prelude::*;
use rustok_api::{HostRuntimeContext, PortContext, PortError, PortErrorKind};
use rustok_order_ports::{
    CancelOrderChangeInput, CancelOrderChangeRequest, ListOrderChangeProjectionsRequest,
    OrderChangeResponse, OrderPostOrderCommandPort, OrderReadPort,
    ReadOrderChangeProjectionRequest, validate_order_change_projection_page,
    validate_order_change_projection_response,
};
use rustok_ui_core::normalize_ui_text as optional_text;
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};
use std::sync::Arc;

use crate::model::{
    CommerceAdminCartSnapshot, CommerceCartPromotionDraft, CommerceCartPromotionPreview,
    CommerceOrderChange, CommerceOrderChangeActionDraft, CommerceOrderChangeList,
};
use crate::model::{CommerceCartPromotionKind, CommerceCartPromotionScope};

const COMMERCE_ADMIN_PROMOTION_CONSUMER: &str = "rustok_commerce.admin_promotion_transport";
const COMMERCE_ADMIN_PROMOTION_BOUNDARY: &str = "commerce_admin_promotion_native_transport";
const PREVIEW_CART_PROMOTION_OPERATION: &str = "preview_cart_promotion";
const APPLY_CART_PROMOTION_OPERATION: &str = "apply_cart_promotion";

const COMMERCE_ADMIN_ORDER_CHANGE_CONSUMER: &str = "rustok_commerce.admin_order_change_transport";
const COMMERCE_ADMIN_ORDER_CHANGE_BOUNDARY: &str = "commerce_admin_order_change_native_transport";
const LIST_ORDER_CHANGES_OPERATION: &str = "list_order_changes";
const APPLY_ORDER_CHANGE_OPERATION: &str = "apply_order_change";
const CANCEL_ORDER_CHANGE_OPERATION: &str = "cancel_order_change";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ApiError {
    Graphql(String),
    ServerFn(String),
}

impl Display for ApiError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Graphql(error) => write!(f, "{error}"),
            Self::ServerFn(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ServerFnError> for ApiError {
    fn from(value: ServerFnError) -> Self {
        Self::ServerFn(value.to_string())
    }
}

pub async fn fetch_order_changes(
    _token: Option<String>,
    _tenant_slug: Option<String>,
    tenant_id: String,
    order_id: Option<String>,
    status: Option<String>,
) -> Result<CommerceOrderChangeList, ApiError> {
    commerce_admin_order_changes_native(tenant_id, order_id, status)
        .await
        .map_err(Into::into)
}

pub async fn apply_order_change(
    _token: Option<String>,
    _tenant_slug: Option<String>,
    tenant_id: String,
    id: String,
    draft: CommerceOrderChangeActionDraft,
) -> Result<CommerceOrderChange, ApiError> {
    commerce_admin_apply_order_change_native(tenant_id, id, draft)
        .await
        .map_err(Into::into)
}

pub async fn cancel_order_change(
    _token: Option<String>,
    _tenant_slug: Option<String>,
    tenant_id: String,
    id: String,
    draft: CommerceOrderChangeActionDraft,
) -> Result<CommerceOrderChange, ApiError> {
    commerce_admin_cancel_order_change_native(tenant_id, id, draft)
        .await
        .map_err(Into::into)
}

pub async fn preview_cart_promotion(
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceCartPromotionPreview, ApiError> {
    commerce_admin_preview_cart_promotion_native(cart_id, payload)
        .await
        .map_err(Into::into)
}

pub async fn apply_cart_promotion(
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceAdminCartSnapshot, ApiError> {
    commerce_admin_apply_cart_promotion_native(cart_id, payload)
        .await
        .map_err(Into::into)
}

fn ensure_permission(
    permissions: &[rustok_api::Permission],
    required: &[rustok_api::Permission],
    message: &str,
) -> Result<(), ServerFnError> {
    if required
        .iter()
        .any(|permission| permissions.iter().any(|value| value == permission))
    {
        Ok(())
    } else {
        Err(ServerFnError::new(format!("Permission denied: {message}")))
    }
}

fn transport_correlation_id(scope: &str, operation: &'static str) -> String {
    format!("{scope}:{operation}:{}", uuid::Uuid::new_v4())
}

fn parse_metadata_json(value: &str) -> Result<serde_json::Value, ServerFnError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Ok(serde_json::Value::Object(Default::default()))
    } else {
        serde_json::from_str(trimmed)
            .map_err(|_| ServerFnError::new("Invalid JSON metadata payload"))
    }
}

fn parse_uuid(value: &str, field: &str) -> Result<uuid::Uuid, ServerFnError> {
    let parsed = uuid::Uuid::parse_str(value.trim())
        .map_err(|_| ServerFnError::new(format!("{field} must be a valid UUID")))?;
    if parsed.is_nil() {
        return Err(ServerFnError::new(format!("{field} must not be nil UUID")));
    }
    Ok(parsed)
}

fn parse_optional_uuid(
    value: Option<String>,
    field: &str,
) -> Result<Option<uuid::Uuid>, ServerFnError> {
    value
        .and_then(|value| optional_text(value.as_str()))
        .map(|value| parse_uuid(value.as_str(), field))
        .transpose()
}

// -----------------------------------------------------------------------------
// Cart-promotion native boundary
// -----------------------------------------------------------------------------

struct PromotionRequestContextFacts {
    request_context_present: bool,
    request_tenant_id_non_nil: Option<bool>,
    request_user_id_present: bool,
    request_user_id_non_nil: Option<bool>,
    channel_id_present: bool,
    channel_id_non_nil: Option<bool>,
    channel_slug_present: bool,
    channel_slug_length: Option<usize>,
    locale_present: bool,
    locale_length: Option<usize>,
}

fn promotion_request_context_facts(
    request_context: Option<&rustok_api::RequestContext>,
) -> PromotionRequestContextFacts {
    PromotionRequestContextFacts {
        request_context_present: request_context.is_some(),
        request_tenant_id_non_nil: request_context.map(|context| !context.tenant_id.is_nil()),
        request_user_id_present: request_context
            .and_then(|context| context.user_id)
            .is_some(),
        request_user_id_non_nil: request_context
            .and_then(|context| context.user_id)
            .map(|value| !value.is_nil()),
        channel_id_present: request_context
            .and_then(|context| context.channel_id)
            .is_some(),
        channel_id_non_nil: request_context
            .and_then(|context| context.channel_id)
            .map(|value| !value.is_nil()),
        channel_slug_present: request_context
            .and_then(|context| context.channel_slug.as_ref())
            .is_some(),
        channel_slug_length: request_context
            .and_then(|context| context.channel_slug.as_ref())
            .map(|value| value.chars().count()),
        locale_present: request_context.is_some(),
        locale_length: request_context.map(|context| context.locale.chars().count()),
    }
}

fn parse_cart_id(value: &str) -> Result<uuid::Uuid, ServerFnError> {
    let parsed =
        uuid::Uuid::parse_str(value.trim()).map_err(|_| ServerFnError::new("Invalid cart_id"))?;
    if parsed.is_nil() {
        return Err(ServerFnError::new("cart_id must not be nil UUID"));
    }
    Ok(parsed)
}

fn parse_optional_line_item_id(
    value: &str,
    scope: &CommerceCartPromotionScope,
) -> Result<Option<uuid::Uuid>, ServerFnError> {
    let trimmed = value.trim();
    match scope {
        CommerceCartPromotionScope::Cart | CommerceCartPromotionScope::Shipping => {
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Err(ServerFnError::new(
                    "line_item_id is allowed only for line_item scope",
                ))
            }
        }
        CommerceCartPromotionScope::LineItem => {
            if trimmed.is_empty() {
                return Err(ServerFnError::new(
                    "line_item_id is required for line_item scope",
                ));
            }
            let parsed = uuid::Uuid::parse_str(trimmed)
                .map_err(|_| ServerFnError::new("Invalid line_item_id"))?;
            if parsed.is_nil() {
                return Err(ServerFnError::new("line_item_id must not be nil UUID"));
            }
            Ok(Some(parsed))
        }
    }
}

fn parse_decimal(value: &str, field_name: &str) -> Result<rust_decimal::Decimal, ServerFnError> {
    value
        .trim()
        .parse::<rust_decimal::Decimal>()
        .map_err(|_| ServerFnError::new(format!("Invalid {field_name}")))
}

fn parse_required_decimal(
    value: &str,
    field_name: &str,
) -> Result<rust_decimal::Decimal, ServerFnError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ServerFnError::new(format!(
            "{field_name} is required for the selected promotion kind"
        )));
    }
    parse_decimal(trimmed, field_name)
}

fn ensure_unused_decimal(value: &str, field_name: &str) -> Result<(), ServerFnError> {
    if value.trim().is_empty() {
        Ok(())
    } else {
        Err(ServerFnError::new(format!(
            "{field_name} must be omitted for the selected promotion kind"
        )))
    }
}

fn normalize_source_id(value: &str) -> Result<String, ServerFnError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(ServerFnError::new("source_id is required"))
    } else {
        Ok(trimmed.to_string())
    }
}

fn promotion_correlation_id(operation: &'static str) -> String {
    transport_correlation_id("commerce-admin-cart-promotion", operation)
}

fn promotion_context_error<E>(
    _error: E,
    operation: &'static str,
    context_kind: &'static str,
    correlation_id: &str,
    code: &'static str,
    public_message: &'static str,
) -> ServerFnError {
    let error_type = std::any::type_name::<E>();
    tracing::error!(
        error_type,
        consumer = COMMERCE_ADMIN_PROMOTION_CONSUMER,
        operation,
        context_kind,
        correlation_id,
        code,
        boundary = COMMERCE_ADMIN_PROMOTION_BOUNDARY,
        "commerce admin promotion request context extraction failed"
    );
    ServerFnError::new(public_message)
}

fn promotion_auth_context_error<E>(
    error: E,
    operation: &'static str,
    correlation_id: &str,
) -> ServerFnError {
    promotion_context_error(
        error,
        operation,
        "auth",
        correlation_id,
        "commerce.admin_promotion_auth_context_unavailable",
        "Commerce admin authentication context is temporarily unavailable",
    )
}

fn promotion_tenant_context_error<E>(
    error: E,
    operation: &'static str,
    correlation_id: &str,
) -> ServerFnError {
    promotion_context_error(
        error,
        operation,
        "tenant",
        correlation_id,
        "commerce.admin_promotion_tenant_context_unavailable",
        "Commerce admin tenant context is temporarily unavailable",
    )
}

async fn optional_promotion_request_context(
    operation: &'static str,
    correlation_id: &str,
) -> Option<rustok_api::RequestContext> {
    match leptos_axum::extract::<rustok_api::RequestContext>().await {
        Ok(context) => Some(context),
        Err(error) => {
            let error_type = std::any::type_name_of_val(&error);
            tracing::warn!(
                error_type,
                consumer = COMMERCE_ADMIN_PROMOTION_CONSUMER,
                operation,
                context_kind = "request",
                correlation_id,
                code = "commerce.admin_promotion_optional_request_context_unavailable",
                boundary = COMMERCE_ADMIN_PROMOTION_BOUNDARY,
                "commerce admin promotion optional request context extraction failed"
            );
            None
        }
    }
}

fn cart_promotion_port_context(
    tenant: &rustok_api::TenantContext,
    auth: &rustok_api::AuthContext,
    request_context: Option<&rustok_api::RequestContext>,
    correlation_id: &str,
    is_write: bool,
) -> rustok_api::PortContext {
    let locale = request_context
        .map(|context| context.locale.as_str())
        .unwrap_or(tenant.default_locale.as_str());
    let channel = request_context.and_then(|context| {
        context
            .channel_slug
            .clone()
            .or_else(|| context.channel_id.map(|value| value.to_string()))
    });

    let mut context = rustok_api::PortContext::new(
        tenant.id.to_string(),
        rustok_api::PortActor::user(auth.user_id.to_string()),
        locale,
        correlation_id.to_string(),
    )
    .with_deadline(std::time::Duration::from_secs(2));

    if let Some(channel) = channel {
        context = context.with_channel(channel);
    }
    if is_write {
        context.with_idempotency_key(correlation_id.to_string())
    } else {
        context
    }
}

fn promotion_port_error(
    error: rustok_api::PortError,
    consumer_operation: &'static str,
    owner_operation: &'static str,
    correlation_id: &str,
    tenant: &rustok_api::TenantContext,
    auth: &rustok_api::AuthContext,
    request_context: Option<&rustok_api::RequestContext>,
    cart_id: uuid::Uuid,
) -> ServerFnError {
    let request_facts = promotion_request_context_facts(request_context);
    let public_message_present = !error.message.trim().is_empty();
    let public_message_length = error.message.chars().count();
    let effective_locale_length = request_context
        .map(|context| context.locale.as_str())
        .unwrap_or(tenant.default_locale.as_str())
        .chars()
        .count();
    let effective_channel_present = request_context
        .and_then(|context| {
            context
                .channel_slug
                .as_ref()
                .map(|_| ())
                .or_else(|| context.channel_id.map(|_| ()))
        })
        .is_some();

    match &error.kind {
        rustok_api::PortErrorKind::Unavailable
        | rustok_api::PortErrorKind::Timeout
        | rustok_api::PortErrorKind::InvariantViolation => {
            tracing::error!(
                owner = "rustok_cart.promotion",
                consumer = COMMERCE_ADMIN_PROMOTION_CONSUMER,
                consumer_operation,
                owner_operation,
                correlation_id,
                tenant_id_non_nil = !tenant.id.is_nil(),
                actor_id_non_nil = !auth.user_id.is_nil(),
                cart_id_non_nil = !cart_id.is_nil(),
                request_context_present = request_facts.request_context_present,
                request_tenant_id_non_nil = ?request_facts.request_tenant_id_non_nil,
                request_user_id_present = request_facts.request_user_id_present,
                request_user_id_non_nil = ?request_facts.request_user_id_non_nil,
                channel_id_present = request_facts.channel_id_present,
                channel_id_non_nil = ?request_facts.channel_id_non_nil,
                channel_slug_present = request_facts.channel_slug_present,
                channel_slug_length = ?request_facts.channel_slug_length,
                locale_present = request_facts.locale_present,
                locale_length = ?request_facts.locale_length,
                effective_locale_length,
                effective_channel_present,
                owner_code_length = error.code.chars().count(),
                public_message_present,
                public_message_length,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = COMMERCE_ADMIN_PROMOTION_BOUNDARY,
                "commerce admin promotion owner call failed"
            );
        }
        _ => {
            tracing::warn!(
                owner = "rustok_cart.promotion",
                consumer = COMMERCE_ADMIN_PROMOTION_CONSUMER,
                consumer_operation,
                owner_operation,
                correlation_id,
                tenant_id_non_nil = !tenant.id.is_nil(),
                actor_id_non_nil = !auth.user_id.is_nil(),
                cart_id_non_nil = !cart_id.is_nil(),
                request_context_present = request_facts.request_context_present,
                request_tenant_id_non_nil = ?request_facts.request_tenant_id_non_nil,
                request_user_id_present = request_facts.request_user_id_present,
                request_user_id_non_nil = ?request_facts.request_user_id_non_nil,
                channel_id_present = request_facts.channel_id_present,
                channel_id_non_nil = ?request_facts.channel_id_non_nil,
                channel_slug_present = request_facts.channel_slug_present,
                channel_slug_length = ?request_facts.channel_slug_length,
                locale_present = request_facts.locale_present,
                locale_length = ?request_facts.locale_length,
                effective_locale_length,
                effective_channel_present,
                owner_code_length = error.code.chars().count(),
                public_message_present,
                public_message_length,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = COMMERCE_ADMIN_PROMOTION_BOUNDARY,
                "commerce admin promotion owner call was rejected"
            );
        }
    }

    ServerFnError::new(
        rustok_commerce::cart_promotion_runtime::public_promotion_error_message(&error),
    )
}

fn cart_promotion_request(
    cart_id: uuid::Uuid,
    payload: &CommerceCartPromotionDraft,
    line_item_id: Option<uuid::Uuid>,
    metadata: serde_json::Value,
) -> Result<rustok_cart_ports::CartPromotionRequest, ServerFnError> {
    let source_id = normalize_source_id(&payload.source_id)?;
    let (kind, amount) = match &payload.kind {
        CommerceCartPromotionKind::PercentageDiscount => {
            ensure_unused_decimal(&payload.amount, "amount")?;
            (
                rustok_cart_ports::CartPromotionKindRequest::PercentageDiscount,
                parse_required_decimal(&payload.discount_percent, "discount_percent")?,
            )
        }
        CommerceCartPromotionKind::FixedDiscount => {
            ensure_unused_decimal(&payload.discount_percent, "discount_percent")?;
            (
                rustok_cart_ports::CartPromotionKindRequest::FixedDiscount,
                parse_required_decimal(&payload.amount, "amount")?,
            )
        }
    };
    let scope = match &payload.scope {
        CommerceCartPromotionScope::Cart => rustok_cart_ports::CartPromotionScopeRequest::Cart,
        CommerceCartPromotionScope::LineItem => {
            rustok_cart_ports::CartPromotionScopeRequest::LineItem
        }
        CommerceCartPromotionScope::Shipping => {
            rustok_cart_ports::CartPromotionScopeRequest::Shipping
        }
    };
    Ok(rustok_cart_ports::CartPromotionRequest {
        cart_id,
        line_item_id,
        scope,
        kind,
        source_id,
        amount,
        metadata,
    })
}

async fn preview_cart_promotion_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: Option<&rustok_api::RequestContext>,
    correlation_id: &str,
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceCartPromotionPreview, ServerFnError> {
    use rustok_api::Permission;

    ensure_permission(
        &auth.permissions,
        &[Permission::ORDERS_READ],
        "orders:read required",
    )?;

    if !tenant.is_active
        || tenant.id.is_nil()
        || auth.user_id.is_nil()
        || auth.tenant_id != tenant.id
        || request_context.is_some_and(|request| {
            request.tenant_id != tenant.id
                || request
                    .user_id
                    .is_some_and(|user_id| user_id != auth.user_id)
        })
    {
        return Err(ServerFnError::new(
            "Commerce promotion tenant/actor context is invalid",
        ));
    }
    let cart_id = parse_cart_id(&cart_id)?;
    let line_item_id = parse_optional_line_item_id(&payload.line_item_id, &payload.scope)?;
    let request = cart_promotion_request(cart_id, &payload, line_item_id, serde_json::Value::Null)?;
    let preview = rustok_commerce::cart_promotion_runtime::read_cart_promotion_preview(
        rustok_commerce::graphql_runtime::selected_cart_promotion_from_host(app_ctx),
        cart_promotion_port_context(tenant, auth, request_context, correlation_id, false),
        request,
    )
    .await
    .map_err(|error| {
        promotion_port_error(
            error,
            PREVIEW_CART_PROMOTION_OPERATION,
            "read_cart_promotion_preview",
            correlation_id,
            tenant,
            auth,
            request_context,
            cart_id,
        )
    })?;

    Ok(map_cart_promotion_preview(payload.scope, preview))
}

async fn apply_cart_promotion_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: Option<&rustok_api::RequestContext>,
    correlation_id: &str,
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceAdminCartSnapshot, ServerFnError> {
    use rustok_api::Permission;

    ensure_permission(
        &auth.permissions,
        &[Permission::ORDERS_UPDATE],
        "orders:update required",
    )?;

    if !tenant.is_active
        || tenant.id.is_nil()
        || auth.user_id.is_nil()
        || auth.tenant_id != tenant.id
        || request_context.is_some_and(|request| {
            request.tenant_id != tenant.id
                || request
                    .user_id
                    .is_some_and(|user_id| user_id != auth.user_id)
        })
    {
        return Err(ServerFnError::new(
            "Commerce promotion tenant/actor context is invalid",
        ));
    }
    let cart_id = parse_cart_id(&cart_id)?;
    let line_item_id = parse_optional_line_item_id(&payload.line_item_id, &payload.scope)?;
    let metadata = parse_metadata_json(&payload.metadata_json)?;
    let request = cart_promotion_request(cart_id, &payload, line_item_id, metadata)?;
    let cart = rustok_commerce::cart_promotion_runtime::apply_cart_promotion(
        rustok_commerce::graphql_runtime::selected_cart_promotion_from_host(app_ctx),
        cart_promotion_port_context(tenant, auth, request_context, correlation_id, true),
        request,
    )
    .await
    .map_err(|error| {
        promotion_port_error(
            error,
            APPLY_CART_PROMOTION_OPERATION,
            "apply_cart_promotion",
            correlation_id,
            tenant,
            auth,
            request_context,
            cart_id,
        )
    })?;

    Ok(map_cart_snapshot(cart))
}

// -----------------------------------------------------------------------------
// Order-change native boundary
// -----------------------------------------------------------------------------

struct OrderChangeRequestContextFacts {
    request_context_present: bool,
    request_tenant_id_non_nil: Option<bool>,
    request_user_id_present: bool,
    request_user_id_non_nil: Option<bool>,
    channel_id_present: bool,
    channel_id_non_nil: Option<bool>,
    channel_slug_present: bool,
    channel_slug_length: Option<usize>,
    locale_present: bool,
    locale_length: Option<usize>,
}

fn order_change_request_context_facts(
    request_context: Option<&rustok_api::RequestContext>,
) -> OrderChangeRequestContextFacts {
    OrderChangeRequestContextFacts {
        request_context_present: request_context.is_some(),
        request_tenant_id_non_nil: request_context.map(|context| !context.tenant_id.is_nil()),
        request_user_id_present: request_context
            .and_then(|context| context.user_id)
            .is_some(),
        request_user_id_non_nil: request_context
            .and_then(|context| context.user_id)
            .map(|value| !value.is_nil()),
        channel_id_present: request_context
            .and_then(|context| context.channel_id)
            .is_some(),
        channel_id_non_nil: request_context
            .and_then(|context| context.channel_id)
            .map(|value| !value.is_nil()),
        channel_slug_present: request_context
            .and_then(|context| context.channel_slug.as_ref())
            .is_some(),
        channel_slug_length: request_context
            .and_then(|context| context.channel_slug.as_ref())
            .map(|value| value.chars().count()),
        locale_present: request_context.is_some(),
        locale_length: request_context.map(|context| context.locale.chars().count()),
    }
}

fn order_change_correlation_id(operation: &'static str) -> String {
    transport_correlation_id("commerce-admin-order-change", operation)
}

fn order_change_context_error<E>(
    _error: E,
    operation: &'static str,
    context_kind: &'static str,
    correlation_id: &str,
    code: &'static str,
    public_message: &'static str,
) -> ServerFnError {
    let error_type = std::any::type_name::<E>();
    tracing::error!(
        error_type,
        consumer = COMMERCE_ADMIN_ORDER_CHANGE_CONSUMER,
        operation,
        context_kind,
        correlation_id,
        code,
        boundary = COMMERCE_ADMIN_ORDER_CHANGE_BOUNDARY,
        "commerce admin order-change request context extraction failed"
    );
    ServerFnError::new(public_message)
}

fn order_change_auth_context_error<E>(
    error: E,
    operation: &'static str,
    correlation_id: &str,
) -> ServerFnError {
    order_change_context_error(
        error,
        operation,
        "auth",
        correlation_id,
        "commerce.admin_order_change_auth_context_unavailable",
        "Commerce admin authentication context is temporarily unavailable",
    )
}

fn order_change_tenant_context_error<E>(
    error: E,
    operation: &'static str,
    correlation_id: &str,
) -> ServerFnError {
    order_change_context_error(
        error,
        operation,
        "tenant",
        correlation_id,
        "commerce.admin_order_change_tenant_context_unavailable",
        "Commerce admin tenant context is temporarily unavailable",
    )
}

async fn optional_order_change_request_context(
    operation: &'static str,
    correlation_id: &str,
) -> Option<rustok_api::RequestContext> {
    match leptos_axum::extract::<rustok_api::RequestContext>().await {
        Ok(context) => Some(context),
        Err(error) => {
            let error_type = std::any::type_name_of_val(&error);
            tracing::warn!(
                error_type,
                consumer = COMMERCE_ADMIN_ORDER_CHANGE_CONSUMER,
                operation,
                context_kind = "request",
                correlation_id,
                code = "commerce.admin_order_change_optional_request_context_unavailable",
                boundary = COMMERCE_ADMIN_ORDER_CHANGE_BOUNDARY,
                "commerce admin order-change optional request context extraction failed"
            );
            None
        }
    }
}

/// Only the host's authoritative optional slots admit a foreign Order capability.
fn selected_order_change_read_port(
    host: &HostRuntimeContext,
) -> Result<Arc<dyn OrderReadPort>, PortError> {
    host.shared_get::<Option<Arc<dyn OrderReadPort>>>()
        .flatten()
        .ok_or_else(|| {
            PortError::unavailable(
                "order.read_unavailable",
                "Selected Order read capability is unavailable",
            )
        })
}

fn selected_order_change_command_port(
    host: &HostRuntimeContext,
) -> Result<Arc<dyn OrderPostOrderCommandPort>, PortError> {
    host.shared_get::<Option<Arc<dyn OrderPostOrderCommandPort>>>()
        .flatten()
        .ok_or_else(|| {
            PortError::unavailable(
                "order.post_order_command_unavailable",
                "Selected Order command capability is unavailable",
            )
        })
}

async fn order_change_port_context(
    host: &HostRuntimeContext,
    tenant: &rustok_api::TenantContext,
    auth: &rustok_api::AuthContext,
    request: Option<&rustok_api::RequestContext>,
    requested_tenant_id: &str,
    permission: rustok_api::Permission,
) -> Result<PortContext, ServerFnError> {
    if !rustok_api::has_effective_permission(&auth.permissions, &permission) {
        return Err(ServerFnError::new(format!(
            "Permission denied: {permission} required"
        )));
    }
    let request =
        request.ok_or_else(|| ServerFnError::new("Commerce request context is unavailable"))?;
    if !tenant.is_active
        || tenant.id.is_nil()
        || auth.user_id.is_nil()
        || auth.tenant_id != tenant.id
        || request.tenant_id != tenant.id
        || request
            .user_id
            .is_some_and(|user_id| user_id != auth.user_id)
        || parse_uuid(requested_tenant_id, "tenant_id")? != tenant.id
    {
        return Err(ServerFnError::new(
            "Commerce order-change tenant/actor context is invalid",
        ));
    }
    let policy = host
        .shared_get::<rustok_api::module_policy::SharedModuleEffectivePolicyReader>()
        .ok_or_else(|| ServerFnError::new("Commerce module policy is temporarily unavailable"))?
        .0
        .resolve(tenant.id)
        .await
        .map_err(|_| ServerFnError::new("Commerce module policy is temporarily unavailable"))?;
    if !policy
        .decisions
        .iter()
        .any(|decision| decision.module_slug == "commerce" && decision.enabled)
    {
        return Err(ServerFnError::new(
            "Commerce module is not enabled for this tenant",
        ));
    }
    let locale = optional_text(&request.locale)
        .or_else(|| optional_text(&tenant.default_locale))
        .unwrap_or_else(|| rustok_api::PLATFORM_FALLBACK_LOCALE.to_string());
    let mut context = PortContext::new(
        tenant.id.to_string(),
        rustok_api::PortActor::user(auth.user_id.to_string()),
        locale,
        request.correlation_id.clone(),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    context.channel = request.channel_slug.clone();
    context.claims = auth.scopes.clone();
    context
        .claims
        .extend(auth.permissions.iter().map(ToString::to_string));
    Ok(context)
}

struct OrderChangeOwnerErrorContext<'a> {
    operation: &'static str,
    correlation_id: &'a str,
    tenant: &'a rustok_api::TenantContext,
    auth: &'a rustok_api::AuthContext,
    request_context: Option<&'a rustok_api::RequestContext>,
    order_id: Option<uuid::Uuid>,
    order_change_id: Option<uuid::Uuid>,
}

fn order_change_owner_error(
    context: OrderChangeOwnerErrorContext<'_>,
    error: PortError,
) -> ServerFnError {
    order_change_port_error(context, "rustok_order", error)
}

fn order_change_port_error(
    context: OrderChangeOwnerErrorContext<'_>,
    owner: &'static str,
    error: PortError,
) -> ServerFnError {
    let (public_code, public_message) = match error.kind {
        PortErrorKind::Validation => (
            "commerce.admin_order_change_invalid",
            "Order change request is invalid",
        ),
        PortErrorKind::NotFound => (
            "commerce.admin_order_change_not_found",
            "Order resource was not found",
        ),
        PortErrorKind::Conflict => (
            "commerce.admin_order_change_state_conflict",
            "Order change conflicts with the current order state",
        ),
        PortErrorKind::Forbidden => (
            "commerce.admin_order_change_forbidden",
            "Order change permission is required",
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            "commerce.admin_order_change_storage_unavailable",
            "Order change is temporarily unavailable",
        ),
        PortErrorKind::InvariantViolation => (
            "commerce.admin_order_change_failed",
            "Order change could not be completed safely",
        ),
    };
    let request_facts = order_change_request_context_facts(context.request_context);
    macro_rules! log_port_error {
        ($level:expr) => {
            tracing::event!($level,
        owner,
        consumer = COMMERCE_ADMIN_ORDER_CHANGE_CONSUMER,
        operation = context.operation,
        correlation_id = context.correlation_id,
        tenant_id_non_nil = !context.tenant.id.is_nil(),
        actor_id_non_nil = !context.auth.user_id.is_nil(),
        order_id_present = context.order_id.is_some(),
        order_id_non_nil = ?context.order_id.map(|value| !value.is_nil()),
        order_change_id_present = context.order_change_id.is_some(),
        order_change_id_non_nil = ?context.order_change_id.map(|value| !value.is_nil()),
        request_context_present = request_facts.request_context_present,
        request_tenant_id_non_nil = ?request_facts.request_tenant_id_non_nil,
        request_user_id_present = request_facts.request_user_id_present,
        request_user_id_non_nil = ?request_facts.request_user_id_non_nil,
        channel_id_present = request_facts.channel_id_present,
        channel_id_non_nil = ?request_facts.channel_id_non_nil,
        channel_slug_present = request_facts.channel_slug_present,
        channel_slug_length = ?request_facts.channel_slug_length,
        locale_present = request_facts.locale_present,
        locale_length = ?request_facts.locale_length,
        error_kind = ?error.kind,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        public_code,
        boundary = COMMERCE_ADMIN_ORDER_CHANGE_BOUNDARY,
        "commerce admin order-change owner operation was refused"
    );
        };
    }
    if matches!(
        error.kind,
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation
    ) {
        log_port_error!(tracing::Level::ERROR);
    } else {
        log_port_error!(tracing::Level::WARN);
    }
    ServerFnError::new(public_message)
}

fn order_change_orchestration_error(
    context: OrderChangeOwnerErrorContext<'_>,
    error: rustok_commerce::OrderChangeOrchestrationError,
) -> ServerFnError {
    use rustok_commerce::{OrderChangeOrchestrationError, PostOrderOrchestrationError};
    match error {
        OrderChangeOrchestrationError::OrderRead(error)
        | OrderChangeOrchestrationError::OrderCommand(error) => {
            order_change_owner_error(context, error)
        }
        OrderChangeOrchestrationError::Payment(error) => {
            order_change_port_error(context, "rustok_payment", error)
        }
        OrderChangeOrchestrationError::PostOrder(PostOrderOrchestrationError::OwnerPort {
            owner,
            error,
        }) => order_change_port_error(context, owner, error),
        OrderChangeOrchestrationError::PostOrder(PostOrderOrchestrationError::Validation(_)) => {
            order_change_port_error(
                context,
                "rustok_commerce",
                PortError::validation(
                    "commerce.order_change_invalid",
                    "Order change request is invalid",
                ),
            )
        }
    }
}

fn map_order_change(change: OrderChangeResponse) -> CommerceOrderChange {
    CommerceOrderChange {
        id: change.id.to_string(),
        tenant_id: change.tenant_id.to_string(),
        order_id: change.order_id.to_string(),
        created_by: change.created_by.to_string(),
        change_type: change.change_type,
        status: change.status,
        description: change.description,
        preview: change.preview.to_string(),
        metadata: change.metadata.to_string(),
        created_at: change.created_at.to_rfc3339(),
        updated_at: change.updated_at.to_rfc3339(),
        applied_at: change.applied_at.map(|value| value.to_rfc3339()),
        cancelled_at: change.cancelled_at.map(|value| value.to_rfc3339()),
    }
}

async fn fetch_order_changes_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: Option<&rustok_api::RequestContext>,
    correlation_id: &str,
    tenant_id: String,
    order_id: Option<String>,
    status: Option<String>,
) -> Result<CommerceOrderChangeList, ServerFnError> {
    let context = order_change_port_context(
        app_ctx,
        tenant,
        auth,
        request_context,
        &tenant_id,
        rustok_api::Permission::ORDERS_READ,
    )
    .await?;
    let order_id = parse_optional_uuid(order_id, "order_id")?;
    let request = ListOrderChangeProjectionsRequest {
        page: 1,
        per_page: 20,
        order_id,
        status: status.and_then(|value| optional_text(&value)),
        change_type: None,
    };
    let error_context = || OrderChangeOwnerErrorContext {
        operation: LIST_ORDER_CHANGES_OPERATION,
        correlation_id,
        tenant,
        auth,
        request_context,
        order_id,
        order_change_id: None,
    };
    let port = selected_order_change_read_port(app_ctx)
        .map_err(|error| order_change_owner_error(error_context(), error))?;
    let result = port
        .list_order_change_projections(context, request.clone())
        .await
        .map_err(|error| order_change_owner_error(error_context(), error))?;
    validate_order_change_projection_page(tenant.id, &request, &result)
        .map_err(|error| order_change_owner_error(error_context(), error))?;
    Ok(CommerceOrderChangeList {
        items: result.items.into_iter().map(map_order_change).collect(),
        total: result.total,
        page: 1,
        per_page: 20,
        has_next: result.total > 20,
    })
}

async fn apply_order_change_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: Option<&rustok_api::RequestContext>,
    correlation_id: &str,
    tenant_id: String,
    id: String,
    draft: CommerceOrderChangeActionDraft,
) -> Result<CommerceOrderChange, ServerFnError> {
    let read = order_change_port_context(
        app_ctx,
        tenant,
        auth,
        request_context,
        &tenant_id,
        rustok_api::Permission::ORDERS_UPDATE,
    )
    .await?;
    let order_change_id = parse_uuid(&id, "order_change_id")?;
    let metadata = parse_metadata_json(&draft.metadata_json)?;
    let command = read
        .clone()
        .with_idempotency_key(rustok_commerce::order_change_apply_key(
            tenant.id,
            auth.user_id,
            order_change_id,
            &metadata,
            None,
        ));
    let error_context = || OrderChangeOwnerErrorContext {
        operation: APPLY_ORDER_CHANGE_OPERATION,
        correlation_id,
        tenant,
        auth,
        request_context,
        order_id: None,
        order_change_id: Some(order_change_id),
    };
    // Both Order and Payment collaborators are selected by the serving host, never constructed here.
    selected_order_change_read_port(app_ctx)
        .map_err(|error| order_change_owner_error(error_context(), error))?;
    selected_order_change_command_port(app_ctx)
        .map_err(|error| order_change_owner_error(error_context(), error))?;
    let service =
        rustok_commerce::graphql_runtime::selected_order_change_orchestration_from_host(app_ctx)
            .ok_or_else(|| {
                order_change_port_error(
                    error_context(),
                    "rustok_commerce",
                    PortError::unavailable(
                        "commerce.order_change_runtime_unavailable",
                        "Selected order change orchestration is unavailable",
                    ),
                )
            })?;
    let result = service
        .apply_order_change_with_owner_ports(
            tenant.id,
            order_change_id,
            read,
            command,
            rustok_api::has_effective_permission(
                &auth.permissions,
                &rustok_api::Permission::PAYMENTS_UPDATE,
            ),
            None,
            metadata,
        )
        .await
        .map_err(|error| order_change_orchestration_error(error_context(), error))?;
    validate_order_change_projection_response(
        tenant.id,
        &ReadOrderChangeProjectionRequest {
            change_id: order_change_id,
        },
        &result.order_change,
    )
    .map_err(|error| order_change_owner_error(error_context(), error))?;
    if result.order_change.status != "applied" {
        return Err(order_change_owner_error(
            error_context(),
            PortError::invariant_violation(
                "order.apply_result_unverified",
                "Order apply result is inconsistent",
            ),
        ));
    }
    Ok(map_order_change(result.order_change))
}

async fn cancel_order_change_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: Option<&rustok_api::RequestContext>,
    correlation_id: &str,
    tenant_id: String,
    id: String,
    draft: CommerceOrderChangeActionDraft,
) -> Result<CommerceOrderChange, ServerFnError> {
    let context = order_change_port_context(
        app_ctx,
        tenant,
        auth,
        request_context,
        &tenant_id,
        rustok_api::Permission::ORDERS_UPDATE,
    )
    .await?;
    let order_change_id = parse_uuid(&id, "order_change_id")?;
    let input = CancelOrderChangeInput {
        reason: optional_text(&draft.reason),
        metadata: parse_metadata_json(&draft.metadata_json)?,
    };
    let context = context.with_idempotency_key(rustok_commerce::order_change_cancel_key(
        tenant.id,
        auth.user_id,
        order_change_id,
        &input,
    ));
    let error_context = || OrderChangeOwnerErrorContext {
        operation: CANCEL_ORDER_CHANGE_OPERATION,
        correlation_id,
        tenant,
        auth,
        request_context,
        order_id: None,
        order_change_id: Some(order_change_id),
    };
    let port = selected_order_change_command_port(app_ctx)
        .map_err(|error| order_change_owner_error(error_context(), error))?;
    let change = port
        .cancel_change(
            context,
            CancelOrderChangeRequest {
                change_id: order_change_id,
                input,
            },
        )
        .await
        .map_err(|error| order_change_owner_error(error_context(), error))?;
    rustok_commerce::validate_order_change_cancel_result(tenant.id, order_change_id, &change)
        .map_err(|error| order_change_owner_error(error_context(), error))?;
    Ok(map_order_change(change))
}

// -----------------------------------------------------------------------------
// Shared response mapping
// -----------------------------------------------------------------------------

fn map_cart_promotion_preview(
    scope: CommerceCartPromotionScope,
    preview: rustok_cart_ports::CartPromotionPreview,
) -> CommerceCartPromotionPreview {
    CommerceCartPromotionPreview {
        kind: match preview.kind {
            rustok_cart_ports::CartPromotionKind::PercentageDiscount => {
                CommerceCartPromotionKind::PercentageDiscount
            }
            rustok_cart_ports::CartPromotionKind::FixedDiscount => {
                CommerceCartPromotionKind::FixedDiscount
            }
        },
        scope,
        line_item_id: preview.line_item_id.map(|value| value.to_string()),
        currency_code: preview.currency_code,
        base_amount: preview.base_amount.normalize().to_string(),
        adjustment_amount: preview.adjustment_amount.normalize().to_string(),
        adjusted_amount: preview.adjusted_amount.normalize().to_string(),
    }
}

fn map_cart_snapshot(cart: rustok_cart_ports::CartResponse) -> CommerceAdminCartSnapshot {
    CommerceAdminCartSnapshot {
        id: cart.id.to_string(),
        currency_code: cart.currency_code,
        shipping_total: cart.shipping_total.normalize().to_string(),
        adjustment_total: cart.adjustment_total.normalize().to_string(),
        total_amount: cart.total_amount.normalize().to_string(),
        adjustments: cart
            .adjustments
            .into_iter()
            .map(|adjustment| crate::model::CommerceAdminCartAdjustment {
                id: adjustment.id.to_string(),
                line_item_id: adjustment.line_item_id.map(|value| value.to_string()),
                source_type: adjustment.source_type,
                source_id: adjustment.source_id,
                scope: adjustment
                    .metadata
                    .get("scope")
                    .and_then(|value| value.as_str())
                    .map(ToString::to_string),
                amount: adjustment.amount.normalize().to_string(),
                currency_code: adjustment.currency_code,
                metadata: adjustment.metadata.to_string(),
            })
            .collect(),
    }
}

// -----------------------------------------------------------------------------
// Mounted native server functions
// -----------------------------------------------------------------------------

#[server(prefix = "/api/fn", endpoint = "commerce/admin/order-changes")]
async fn commerce_admin_order_changes_native(
    tenant_id: String,
    order_id: Option<String>,
    status: Option<String>,
) -> Result<CommerceOrderChangeList, ServerFnError> {
    use leptos::prelude::expect_context;
    use rustok_api::{AuthContext, TenantContext};

    let operation = LIST_ORDER_CHANGES_OPERATION;
    let correlation_id = order_change_correlation_id(operation);
    let app_ctx = expect_context::<HostRuntimeContext>();
    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(|error| order_change_auth_context_error(error, operation, &correlation_id))?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|error| order_change_tenant_context_error(error, operation, &correlation_id))?;
    let request_context = optional_order_change_request_context(operation, &correlation_id).await;
    let correlation_id = request_context
        .as_ref()
        .map(|request| request.correlation_id.clone())
        .unwrap_or(correlation_id);

    fetch_order_changes_native_with_context(
        &app_ctx,
        &auth,
        &tenant,
        request_context.as_ref(),
        &correlation_id,
        tenant_id,
        order_id,
        status,
    )
    .await
}

#[server(prefix = "/api/fn", endpoint = "commerce/admin/apply-order-change")]
async fn commerce_admin_apply_order_change_native(
    tenant_id: String,
    id: String,
    draft: CommerceOrderChangeActionDraft,
) -> Result<CommerceOrderChange, ServerFnError> {
    use leptos::prelude::expect_context;
    use rustok_api::{AuthContext, TenantContext};

    let operation = APPLY_ORDER_CHANGE_OPERATION;
    let correlation_id = order_change_correlation_id(operation);
    let app_ctx = expect_context::<HostRuntimeContext>();
    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(|error| order_change_auth_context_error(error, operation, &correlation_id))?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|error| order_change_tenant_context_error(error, operation, &correlation_id))?;
    let request_context = optional_order_change_request_context(operation, &correlation_id).await;
    let correlation_id = request_context
        .as_ref()
        .map(|request| request.correlation_id.clone())
        .unwrap_or(correlation_id);

    apply_order_change_native_with_context(
        &app_ctx,
        &auth,
        &tenant,
        request_context.as_ref(),
        &correlation_id,
        tenant_id,
        id,
        draft,
    )
    .await
}

#[server(prefix = "/api/fn", endpoint = "commerce/admin/cancel-order-change")]
async fn commerce_admin_cancel_order_change_native(
    tenant_id: String,
    id: String,
    draft: CommerceOrderChangeActionDraft,
) -> Result<CommerceOrderChange, ServerFnError> {
    use leptos::prelude::expect_context;
    use rustok_api::{AuthContext, TenantContext};

    let operation = CANCEL_ORDER_CHANGE_OPERATION;
    let correlation_id = order_change_correlation_id(operation);
    let app_ctx = expect_context::<HostRuntimeContext>();
    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(|error| order_change_auth_context_error(error, operation, &correlation_id))?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|error| order_change_tenant_context_error(error, operation, &correlation_id))?;
    let request_context = optional_order_change_request_context(operation, &correlation_id).await;
    let correlation_id = request_context
        .as_ref()
        .map(|request| request.correlation_id.clone())
        .unwrap_or(correlation_id);

    cancel_order_change_native_with_context(
        &app_ctx,
        &auth,
        &tenant,
        request_context.as_ref(),
        &correlation_id,
        tenant_id,
        id,
        draft,
    )
    .await
}

#[server(prefix = "/api/fn", endpoint = "commerce/admin/preview-cart-promotion")]
async fn commerce_admin_preview_cart_promotion_native(
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceCartPromotionPreview, ServerFnError> {
    use leptos::prelude::expect_context;
    use rustok_api::{AuthContext, TenantContext};

    let operation = PREVIEW_CART_PROMOTION_OPERATION;
    let correlation_id = promotion_correlation_id(operation);
    let app_ctx = expect_context::<HostRuntimeContext>();
    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(|error| promotion_auth_context_error(error, operation, &correlation_id))?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|error| promotion_tenant_context_error(error, operation, &correlation_id))?;
    let request_context = optional_promotion_request_context(operation, &correlation_id).await;

    preview_cart_promotion_native_with_context(
        &app_ctx,
        &auth,
        &tenant,
        request_context.as_ref(),
        &correlation_id,
        cart_id,
        payload,
    )
    .await
}

#[server(prefix = "/api/fn", endpoint = "commerce/admin/apply-cart-promotion")]
async fn commerce_admin_apply_cart_promotion_native(
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceAdminCartSnapshot, ServerFnError> {
    use leptos::prelude::expect_context;
    use rustok_api::{AuthContext, TenantContext};

    let operation = APPLY_CART_PROMOTION_OPERATION;
    let correlation_id = promotion_correlation_id(operation);
    let app_ctx = expect_context::<HostRuntimeContext>();
    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(|error| promotion_auth_context_error(error, operation, &correlation_id))?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|error| promotion_tenant_context_error(error, operation, &correlation_id))?;
    let request_context = optional_promotion_request_context(operation, &correlation_id).await;

    apply_cart_promotion_native_with_context(
        &app_ctx,
        &auth,
        &tenant,
        request_context.as_ref(),
        &correlation_id,
        cart_id,
        payload,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::Permission;

    mod order_fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../rustok-order/tests/support/mod.rs"
        ));
    }

    struct FixturePolicy {
        tenant_id: uuid::Uuid,
        enabled: bool,
    }
    #[async_trait::async_trait]
    impl rustok_api::module_policy::ModuleEffectivePolicyReader for FixturePolicy {
        async fn resolve(
            &self,
            tenant_id: uuid::Uuid,
        ) -> Result<
            rustok_api::ModuleEffectivePolicyView,
            rustok_api::module_policy::ModuleEffectivePolicyReaderError,
        > {
            if tenant_id != self.tenant_id {
                return Err(
                    rustok_api::module_policy::ModuleEffectivePolicyReaderError::Unavailable,
                );
            }
            Ok(rustok_api::ModuleEffectivePolicyView {
                policy_revision: "fixture".into(),
                decisions: vec![rustok_api::ModuleEffectivePolicyDecisionView {
                    module_slug: "commerce".into(),
                    enabled: self.enabled,
                    selection_source:
                        rustok_api::ModuleEffectivePolicySelectionSource::TenantOverride,
                    policy_revision: "fixture".into(),
                    denial_reasons: vec![],
                }],
            })
        }
    }

    struct SelectedOrderFixture {
        app: HostRuntimeContext,
        auth: rustok_api::AuthContext,
        tenant: rustok_api::TenantContext,
        request: rustok_api::RequestContext,
        order_service: rustok_order::OrderService,
        order_id: uuid::Uuid,
        change_id: uuid::Uuid,
    }

    async fn selected_order_fixture(
        change_type: &str,
        preview: serde_json::Value,
    ) -> SelectedOrderFixture {
        use rustok_order::dto::{
            CreateOrderChangeInput, CreateOrderInput, CreateOrderLineItemInput,
            OrderLineFulfillmentRequirement,
        };
        use rustok_test_utils::{mock_non_durable_event_bus, setup_test_db};
        use serde_json::json;
        use uuid::Uuid;
        let db = setup_test_db().await;
        order_fixture::ensure_order_schema(&db).await;
        let events = mock_non_durable_event_bus();
        let runtime = rustok_order::OrderServiceRuntime::new(
            Some(flex::in_process_attached_values_transaction_port(
                flex_ports::FlexDonorRegistry::owner_values([("order", "order")])
                    .expect("static Order donor definition"),
            )),
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        );
        let tenant = rustok_api::TenantContext {
            id: Uuid::new_v4(),
            slug: "acme".into(),
            name: "Acme".into(),
            domain: None,
            settings: json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        let auth = rustok_api::AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id: tenant.id,
            permissions: vec![Permission::ORDERS_READ, Permission::ORDERS_UPDATE],
            client_id: None,
            scopes: vec![],
            grant_type: "password".into(),
        };
        let request = rustok_api::RequestContext {
            tenant_id: tenant.id,
            user_id: Some(auth.user_id),
            correlation_id: "fixture-request".into(),
            channel_id: None,
            channel_slug: Some("web".into()),
            channel_resolution_source: None,
            locale: "ru-RU".into(),
        };
        let order_service = runtime.service(db.clone(), events.clone());
        let order = order_service
            .create_order(
                tenant.id,
                auth.user_id,
                CreateOrderInput {
                    customer_id: Some(Uuid::new_v4()),
                    currency_code: "usd".into(),
                    shipping_total: rust_decimal::Decimal::ZERO,
                    line_items: vec![CreateOrderLineItemInput {
                        product_id: None,
                        variant_id: None,
                        fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                        shipping_profile_slug: Some("default".into()),
                        seller_id: None,
                        sku: Some("POST-ORDER-1".into()),
                        title: "Post-order operator item".into(),
                        quantity: 1,
                        unit_price: rust_decimal::Decimal::new(1250, 2),
                        metadata: json!({}),
                    }],
                    adjustments: Vec::new(),
                    tax_lines: Vec::new(),
                    metadata: json!({}),
                },
            )
            .await
            .expect("create order");
        let pending = order_service
            .create_order_change(
                tenant.id,
                auth.user_id,
                order.id,
                "commerce-admin-order-change-seed",
                CreateOrderChangeInput {
                    change_type: change_type.into(),
                    description: Some("Operator change".into()),
                    preview,
                    metadata: json!({"order_return_id": Uuid::new_v4().to_string()}),
                },
            )
            .await
            .expect("create pending order change");
        let read = rustok_order::in_process_order_read_port_with_runtime(
            db.clone(),
            events.clone(),
            Some(runtime.clone()),
        );
        let post = rustok_order::in_process_order_post_order_command_port_with_runtime(
            db.clone(),
            events,
            Some(runtime),
        );
        let app = HostRuntimeContext::new(db.clone())
            .with_shared_value(Some(read.clone()))
            .with_shared_value(read)
            .with_shared_value(Some(post.clone()))
            .with_shared_value(post)
            .with_shared_value(
                rustok_api::module_policy::SharedModuleEffectivePolicyReader(Arc::new(
                    FixturePolicy {
                        tenant_id: tenant.id,
                        enabled: true,
                    },
                )),
            )
            .with_shared_value(
                rustok_commerce::graphql_runtime::CommercePaymentReadRuntime::new(
                    rustok_payment_ports::PaymentAdminReadRuntime::new(
                        rustok_payment::in_process_payment_admin_read_port(db.clone()),
                    ),
                    rustok_payment_ports::PaymentOrderReadRuntime::new(
                        rustok_payment::in_process_payment_order_read_port(db.clone()),
                    ),
                    rustok_payment_ports::PaymentCartReadRuntime::new(
                        rustok_payment::in_process_payment_cart_read_port(db.clone()),
                    ),
                ),
            )
            .with_shared_value(
                (|db: sea_orm::DatabaseConnection,
                  registry: rustok_payment::providers::PaymentProviderRegistry| {
                    rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime::new(
                        rustok_payment_ports::PaymentCollectionRuntime::new(
                            rustok_payment::in_process_payment_collection_port(db.clone()),
                        ),
                        rustok_payment_ports::PaymentAdminCollectionCommandRuntime::new(
                            rustok_payment::in_process_payment_admin_collection_command_port(
                                db.clone(),
                                registry.clone(),
                                rustok_commerce::checkout_execution_admission_port(db.clone()),
                            ),
                        ),
                        rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
                            rustok_payment::in_process_payment_admin_refund_command_port(
                                db, registry,
                            ),
                        ),
                    )
                })(
                    db,
                    rustok_payment::providers::PaymentProviderRegistry::with_manual_provider(),
                ),
            );
        SelectedOrderFixture {
            app,
            auth,
            tenant,
            request,
            order_service,
            order_id: order.id,
            change_id: pending.id,
        }
    }

    fn draft(metadata: &str, reason: &str) -> CommerceOrderChangeActionDraft {
        CommerceOrderChangeActionDraft {
            metadata_json: metadata.into(),
            reason: reason.into(),
        }
    }

    #[tokio::test]
    async fn apply_order_change_native_with_context_uses_order_service_lifecycle() {
        let fixture = selected_order_fixture(
            "claim",
            serde_json::json!({"replacement_sku":"POST-ORDER-2"}),
        )
        .await;
        let change = apply_order_change_native_with_context(
            &fixture.app,
            &fixture.auth,
            &fixture.tenant,
            Some(&fixture.request),
            "apply",
            fixture.tenant.id.to_string(),
            fixture.change_id.to_string(),
            draft(r#"{"operator":"returns-desk"}"#, ""),
        )
        .await
        .expect("apply selected Commerce orchestration");
        assert_eq!(change.id, fixture.change_id.to_string());
        assert_eq!(change.status, "applied");
        assert!(change.applied_at.is_some());
        assert!(change.cancelled_at.is_none());
        assert!(change.metadata.contains("returns-desk"));
        assert!(change.metadata.contains("apply_action"));
        let replay = apply_order_change_native_with_context(
            &fixture.app,
            &fixture.auth,
            &fixture.tenant,
            Some(&fixture.request),
            "another-attempt",
            fixture.tenant.id.to_string(),
            fixture.change_id.to_string(),
            draft(r#"{"operator":"returns-desk"}"#, ""),
        )
        .await
        .expect("exact retry");
        assert_eq!(replay.id, change.id);
        assert_eq!(replay.applied_at, change.applied_at);
        assert_eq!(replay.metadata, change.metadata);
        let persisted = fixture
            .order_service
            .get_order_change(fixture.tenant.id, fixture.change_id)
            .await
            .unwrap();
        assert_eq!(persisted.status, "applied");
    }

    #[tokio::test]
    async fn fetch_order_changes_native_with_context_filters_pending_changes() {
        let f = selected_order_fixture(
            "exchange",
            serde_json::json!({"replacement_sku":"POST-ORDER-2"}),
        )
        .await;
        let context = order_change_port_context(
            &f.app,
            &f.tenant,
            &f.auth,
            Some(&f.request),
            &f.tenant.id.to_string(),
            Permission::ORDERS_READ,
        )
        .await
        .unwrap();
        assert_eq!(context.tenant_id, f.tenant.id.to_string());
        assert_eq!(context.actor.id, f.auth.user_id.to_string());
        assert_eq!(context.channel.as_deref(), Some("web"));
        assert_eq!(context.locale, "ru-RU");
        assert_eq!(context.correlation_id, f.request.correlation_id);
        assert_eq!(context.deadline_ms, Some(2000));
        assert!(
            context
                .claims
                .contains(&Permission::ORDERS_READ.to_string())
        );
        let list = fetch_order_changes_native_with_context(
            &f.app,
            &f.auth,
            &f.tenant,
            Some(&f.request),
            "list",
            f.tenant.id.to_string(),
            Some(f.order_id.to_string()),
            Some("pending".into()),
        )
        .await
        .expect("selected bounded list");
        assert_eq!(
            (list.total, list.page, list.per_page, list.has_next),
            (1, 1, 20, false)
        );
        let change = &list.items[0];
        assert_eq!(change.id, f.change_id.to_string());
        assert_eq!(change.order_id, f.order_id.to_string());
        assert_eq!(change.change_type, "exchange");
        assert_eq!(change.status, "pending");
        assert!(change.preview.contains("replacement_sku"));
        assert!(change.metadata.contains("order_return_id"));
        let withheld = f
            .app
            .clone()
            .with_shared_value(None::<Arc<dyn OrderReadPort>>);
        assert!(
            fetch_order_changes_native_with_context(
                &withheld,
                &f.auth,
                &f.tenant,
                Some(&f.request),
                "list",
                f.tenant.id.to_string(),
                None,
                None
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("unavailable")
        );
    }

    #[tokio::test]
    async fn cancel_order_change_native_with_context_records_reason_patch() {
        let f = selected_order_fixture("exchange", serde_json::json!({})).await;
        let change = cancel_order_change_native_with_context(
            &f.app,
            &f.auth,
            &f.tenant,
            Some(&f.request),
            "cancel",
            f.tenant.id.to_string(),
            f.change_id.to_string(),
            draft(
                r#"{"operator":"returns-desk"}"#,
                "customer withdrew exchange",
            ),
        )
        .await
        .expect("cancel selected owner");
        assert_eq!(change.status, "cancelled");
        assert!(change.cancelled_at.is_some());
        assert!(change.metadata.contains("returns-desk"));
        assert!(change.metadata.contains("customer withdrew exchange"));
        let replay = cancel_order_change_native_with_context(
            &f.app,
            &f.auth,
            &f.tenant,
            Some(&f.request),
            "cancel-retry",
            f.tenant.id.to_string(),
            f.change_id.to_string(),
            draft(
                r#"{"operator":"returns-desk"}"#,
                "customer withdrew exchange",
            ),
        )
        .await
        .expect("exact retry");
        assert_eq!(replay.id, change.id);
        assert_eq!(replay.cancelled_at, change.cancelled_at);
    }

    #[tokio::test]
    async fn fetch_order_changes_native_with_context_enforces_orders_read_permission() {
        let mut f = selected_order_fixture("claim", serde_json::json!({})).await;
        f.auth.permissions.clear();
        let error = fetch_order_changes_native_with_context(
            &f.app,
            &f.auth,
            &f.tenant,
            Some(&f.request),
            "list",
            f.tenant.id.to_string(),
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("Permission denied"));
    }

    #[tokio::test]
    async fn native_order_change_refuses_withdrawn_mutation_and_untrusted_scope_before_effects() {
        let f = selected_order_fixture(
            "exchange",
            serde_json::json!({"difference_refund_amount":"4.00"}),
        )
        .await;
        let withheld = f
            .app
            .clone()
            .with_shared_value(None::<Arc<dyn OrderPostOrderCommandPort>>);
        for host in [&withheld, &f.app] {
            let error = apply_order_change_native_with_context(
                host,
                &f.auth,
                &f.tenant,
                Some(&f.request),
                "apply",
                f.tenant.id.to_string(),
                f.change_id.to_string(),
                draft("{}", ""),
            )
            .await
            .unwrap_err();
            if std::ptr::eq(host, &withheld) {
                assert!(error.to_string().contains("unavailable"));
            } else {
                assert!(error.to_string().contains("permission"));
            }
        }
        let disabled = f.app.clone().with_shared_value(
            rustok_api::module_policy::SharedModuleEffectivePolicyReader(Arc::new(FixturePolicy {
                tenant_id: f.tenant.id,
                enabled: false,
            })),
        );
        for (host, request) in [
            (&withheld, Some(&f.request)),
            (&f.app, None),
            (&disabled, Some(&f.request)),
        ] {
            assert!(
                cancel_order_change_native_with_context(
                    host,
                    &f.auth,
                    &f.tenant,
                    request,
                    "cancel",
                    f.tenant.id.to_string(),
                    f.change_id.to_string(),
                    draft("{}", "reason")
                )
                .await
                .is_err()
            );
        }
        let mut foreign = f.request.clone();
        foreign.tenant_id = uuid::Uuid::new_v4();
        assert!(
            cancel_order_change_native_with_context(
                &f.app,
                &f.auth,
                &f.tenant,
                Some(&foreign),
                "cancel",
                f.tenant.id.to_string(),
                f.change_id.to_string(),
                draft("{}", "reason")
            )
            .await
            .is_err()
        );
        assert_eq!(
            f.order_service
                .get_order_change(f.tenant.id, f.change_id)
                .await
                .unwrap()
                .status,
            "pending"
        );
    }

    #[test]
    fn ensure_permission_validates_required_permissions() {
        let permissions = vec![Permission::ORDERS_READ];
        assert!(ensure_permission(&permissions, &[Permission::ORDERS_READ], "orders:read").is_ok());
        assert!(
            ensure_permission(&permissions, &[Permission::ORDERS_UPDATE], "orders:update").is_err()
        );
    }

    #[test]
    fn parse_uuid_and_optional_uuid_work_as_expected() {
        let valid_uuid_str = "a1a2a3a4-b1b2-c1c2-d1d2-d3d4d5d6d7d8";
        let parsed = parse_uuid(valid_uuid_str, "test_id").expect("valid uuid");
        assert_eq!(parsed.to_string(), valid_uuid_str);

        assert!(parse_uuid("not-a-uuid", "test_id").is_err());
        assert!(parse_uuid(&uuid::Uuid::nil().to_string(), "test_id").is_err());

        assert_eq!(
            parse_optional_uuid(Some(valid_uuid_str.to_string()), "test_id").unwrap(),
            Some(parsed)
        );
        assert_eq!(
            parse_optional_uuid(Some("   ".to_string()), "test_id").unwrap(),
            None
        );
        assert_eq!(parse_optional_uuid(None, "test_id").unwrap(), None);
        assert!(parse_optional_uuid(Some("invalid".to_string()), "test_id").is_err());
    }

    #[test]
    fn parse_cart_id_validates_cart_uuid() {
        let valid = uuid::Uuid::new_v4();
        assert_eq!(parse_cart_id(&valid.to_string()).unwrap(), valid);
        assert!(parse_cart_id("bad").is_err());
    }

    #[test]
    fn parse_optional_line_item_id_enforces_scope_rules() {
        let item_id = uuid::Uuid::new_v4();

        // Scope Cart/Shipping: must be empty
        assert_eq!(
            parse_optional_line_item_id("", &CommerceCartPromotionScope::Cart).unwrap(),
            None
        );
        assert_eq!(
            parse_optional_line_item_id("  ", &CommerceCartPromotionScope::Shipping).unwrap(),
            None
        );
        assert!(
            parse_optional_line_item_id(&item_id.to_string(), &CommerceCartPromotionScope::Cart)
                .is_err()
        );
        assert!(
            parse_optional_line_item_id(
                &item_id.to_string(),
                &CommerceCartPromotionScope::Shipping
            )
            .is_err()
        );

        // Scope LineItem: must be non-empty valid UUID
        assert_eq!(
            parse_optional_line_item_id(
                &item_id.to_string(),
                &CommerceCartPromotionScope::LineItem
            )
            .unwrap(),
            Some(item_id)
        );
        assert!(parse_optional_line_item_id("", &CommerceCartPromotionScope::LineItem).is_err());
        assert!(
            parse_optional_line_item_id("invalid", &CommerceCartPromotionScope::LineItem).is_err()
        );
    }

    #[test]
    fn decimal_parsers_enforce_promotion_kind_invariants() {
        assert_eq!(
            parse_decimal("12.34", "field").unwrap(),
            rust_decimal::Decimal::new(1234, 2)
        );
        assert!(parse_decimal("abc", "field").is_err());

        assert_eq!(
            parse_required_decimal("50", "discount_percent").unwrap(),
            rust_decimal::Decimal::new(50, 0)
        );
        assert!(parse_required_decimal("  ", "discount_percent").is_err());

        assert!(ensure_unused_decimal("", "amount").is_ok());
        assert!(ensure_unused_decimal("   ", "amount").is_ok());
        assert!(ensure_unused_decimal("10.00", "amount").is_err());
    }

    #[test]
    fn parse_metadata_json_handles_empty_and_valid_payloads() {
        assert_eq!(
            parse_metadata_json("").unwrap(),
            serde_json::Value::Object(Default::default())
        );
        assert_eq!(
            parse_metadata_json("   ").unwrap(),
            serde_json::Value::Object(Default::default())
        );
        assert!(parse_metadata_json(r#"{"key":"value"}"#).is_ok());
        assert!(parse_metadata_json("{invalid").is_err());
    }

    #[test]
    fn normalize_source_id_trims_and_requires_non_empty() {
        assert_eq!(normalize_source_id("  operator-1  ").unwrap(), "operator-1");
        assert!(normalize_source_id("   ").is_err());
    }

    #[test]
    fn order_change_error_mapping_maps_safely() {
        let auth = rustok_api::AuthContext {
            user_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            tenant_id: uuid::Uuid::new_v4(),
            permissions: vec![Permission::ORDERS_READ],
            client_id: None,
            scopes: vec![],
            grant_type: "password".to_string(),
        };
        let tenant = rustok_api::TenantContext {
            id: uuid::Uuid::new_v4(),
            slug: "test-tenant".to_string(),
            name: "Test Tenant".to_string(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".to_string(),
            is_active: true,
        };
        let context = OrderChangeOwnerErrorContext {
            operation: "test_op",
            correlation_id: "corr-123",
            tenant: &tenant,
            auth: &auth,
            request_context: None,
            order_id: None,
            order_change_id: None,
        };

        let err = order_change_owner_error(
            context,
            PortError::not_found("order.not_found", "raw owner secret"),
        );
        assert!(err.to_string().contains("not found"));
    }
}

#[cfg(test)]
mod promotion_tests {
    use super::*;
    use rustok_api::Permission;
    use rustok_api::{AuthContext, HostRuntimeContext, TenantContext};
    use rustok_cart::dto::{AddCartLineItemInput, CreateCartInput};
    use rustok_fulfillment::FulfillmentService;
    use rustok_fulfillment::dto::CreateShippingOptionInput;
    use rustok_test_utils::db::setup_test_db;
    use rustok_test_utils::mock_non_durable_event_bus;
    use serde_json::json;

    mod support {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../rustok-cart/tests/support/mod.rs"
        ));
    }

    fn test_app_context(db: sea_orm::DatabaseConnection) -> HostRuntimeContext {
        HostRuntimeContext::new(db.clone())
            .with_shared_value(Some(support::shipping_runtime(&db).promotion_port(db)))
            .with_shared_value(mock_non_durable_event_bus())
    }

    fn test_tenant() -> TenantContext {
        TenantContext {
            id: uuid::Uuid::new_v4(),
            slug: "acme".to_string(),
            name: "Acme".to_string(),
            domain: None,
            settings: json!({}),
            default_locale: "en".to_string(),
            is_active: true,
        }
    }

    fn auth_with_permissions(tenant_id: uuid::Uuid, permissions: Vec<Permission>) -> AuthContext {
        AuthContext {
            user_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            tenant_id,
            permissions,
            client_id: None,
            scopes: vec![],
            grant_type: "password".to_string(),
        }
    }

    async fn seed_tenant_context(db: &sea_orm::DatabaseConnection, tenant: &TenantContext) {
        rustok_test_host::insert_project(
            db,
            tenant.id,
            &tenant.name,
            &tenant.slug,
            &tenant.default_locale,
            tenant.domain.as_deref(),
        )
        .await
        .expect("insert commerce project");
    }

    async fn create_shipping_option_for_cart(
        db: &sea_orm::DatabaseConnection,
        tenant_id: uuid::Uuid,
    ) -> uuid::Uuid {
        let service = FulfillmentService::new(db.clone());
        let option = service
            .create_shipping_option(
                tenant_id,
                CreateShippingOptionInput {
                    provider_id: Some("manual".to_string()),
                    amount: rust_decimal::Decimal::new(999, 2),
                    currency_code: "EUR".to_string(),
                    allowed_shipping_profile_slugs: Some(vec!["default".to_string()]),
                    translations: vec![rustok_fulfillment::dto::ShippingOptionTranslationInput {
                        locale: "en".to_string(),
                        name: "Standard shipping".to_string(),
                    }],
                    metadata: json!({}),
                },
            )
            .await
            .expect("create shipping option");
        option.id
    }

    async fn seed_cart_with_shipping(
        db: &sea_orm::DatabaseConnection,
        tenant: &TenantContext,
    ) -> (uuid::Uuid, uuid::Uuid) {
        support::ensure_cart_schema(db).await;
        if db.get_database_backend() == sea_orm::DbBackend::Sqlite {
            rustok_fulfillment::migrations::migrations()
                .into_iter()
                .find(|migration| {
                    migration.name()
                        == "m20260912_000118_add_shipping_option_translation_change_journal"
                })
                .expect("registered Fulfillment translation journal migration")
                .up(&sea_orm_migration::SchemaManager::new(db))
                .await
                .expect("install Fulfillment translation journal fixture");
        }
        seed_tenant_context(db, tenant).await;

        let cart_service = support::shipping_runtime(db).cart_service(db.clone());
        let shipping_option_id = create_shipping_option_for_cart(db, tenant.id).await;
        let cart = cart_service
            .create_cart(
                tenant.id,
                CreateCartInput {
                    customer_id: None,
                    email: Some("cart@example.com".to_string()),
                    region_id: None,
                    country_code: Some("DE".to_string()),
                    locale_code: Some("en".to_string()),
                    selected_shipping_option_id: Some(shipping_option_id),
                    currency_code: "EUR".to_string(),
                    metadata: json!({}),
                },
            )
            .await
            .expect("create cart");
        let cart = cart_service
            .add_line_item(
                tenant.id,
                cart.id,
                AddCartLineItemInput {
                    product_id: None,
                    variant_id: None,
                    fulfillment_requirement:
                        rustok_cart_ports::CartLineFulfillmentRequirement::Physical,
                    shipping_profile_slug: Some("default".to_string()),
                    sku: Some("SKU-1".to_string()),
                    title: "Operator line".to_string(),
                    quantity: 1,
                    unit_price: rust_decimal::Decimal::new(1999, 2),
                    metadata: json!({}),
                },
            )
            .await
            .expect("add line item");
        (cart.id, cart.line_items[0].id)
    }

    #[tokio::test]
    async fn withdrawn_promotion_refuses_before_native_cart_mutation() {
        let db = setup_test_db().await;
        let tenant = test_tenant();
        let auth = auth_with_permissions(tenant.id, vec![Permission::ORDERS_UPDATE]);
        let (cart_id, _) = seed_cart_with_shipping(&db, &tenant).await;
        let native = support::shipping_runtime(&db);
        let app = HostRuntimeContext::new(db.clone())
            .with_shared_value(native.promotion_port(db.clone()))
            .with_shared_value::<Option<Arc<dyn rustok_cart_ports::CartPromotionPort>>>(None);
        let error = apply_cart_promotion_native_with_context(
            &app,
            &auth,
            &tenant,
            None,
            "withdrawn-promotion",
            cart_id.to_string(),
            CommerceCartPromotionDraft {
                kind: CommerceCartPromotionKind::FixedDiscount,
                scope: CommerceCartPromotionScope::Shipping,
                line_item_id: String::new(),
                source_id: "must-not-apply".into(),
                discount_percent: String::new(),
                amount: "4.99".into(),
                metadata_json: String::new(),
            },
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Cart promotion is temporarily unavailable")
        );
        let stored = native
            .cart_service(db)
            .get_cart(tenant.id, cart_id)
            .await
            .unwrap();
        assert!(stored.adjustments.is_empty());
    }

    #[tokio::test]
    async fn preview_cart_promotion_native_with_context_supports_shipping_scope() {
        let db = setup_test_db().await;
        let app = test_app_context(db.clone());
        let tenant = test_tenant();
        let auth = auth_with_permissions(tenant.id, vec![Permission::ORDERS_READ]);
        let (cart_id, _) = seed_cart_with_shipping(&db, &tenant).await;

        let preview = preview_cart_promotion_native_with_context(
            &app,
            &auth,
            &tenant,
            None,
            "promotion-fixture",
            cart_id.to_string(),
            CommerceCartPromotionDraft {
                kind: CommerceCartPromotionKind::PercentageDiscount,
                scope: CommerceCartPromotionScope::Shipping,
                line_item_id: String::new(),
                source_id: "promo-shipping-native".to_string(),
                discount_percent: "50".to_string(),
                amount: String::new(),
                metadata_json: String::new(),
            },
        )
        .await
        .expect("preview shipping promotion");

        assert_eq!(preview.kind, CommerceCartPromotionKind::PercentageDiscount);
        assert_eq!(preview.scope, CommerceCartPromotionScope::Shipping);
        assert_eq!(preview.line_item_id, None);
        assert_eq!(preview.currency_code, "EUR");
        assert_eq!(preview.base_amount, "9.99");
        assert_eq!(preview.adjustment_amount, "4.99");
        assert_eq!(preview.adjusted_amount, "5");
    }

    #[tokio::test]
    async fn apply_cart_promotion_native_with_context_snapshots_shipping_adjustment() {
        let db = setup_test_db().await;
        let app = test_app_context(db.clone());
        let tenant = test_tenant();
        let auth = auth_with_permissions(tenant.id, vec![Permission::ORDERS_UPDATE]);
        let (cart_id, _) = seed_cart_with_shipping(&db, &tenant).await;

        let cart = apply_cart_promotion_native_with_context(
            &app,
            &auth,
            &tenant,
            None,
            "promotion-fixture",
            cart_id.to_string(),
            CommerceCartPromotionDraft {
                kind: CommerceCartPromotionKind::FixedDiscount,
                scope: CommerceCartPromotionScope::Shipping,
                line_item_id: String::new(),
                source_id: "promo-shipping-native".to_string(),
                discount_percent: String::new(),
                amount: "4.99".to_string(),
                metadata_json: "{\"campaign\":\"native-operator\"}".to_string(),
            },
        )
        .await
        .expect("apply shipping promotion");

        assert_eq!(cart.shipping_total, "9.99");
        assert_eq!(cart.adjustment_total, "4.99");
        assert_eq!(cart.total_amount, "24.99");
        assert_eq!(cart.adjustments.len(), 1);
        let adjustment = &cart.adjustments[0];
        assert_eq!(adjustment.source_type, "promotion");
        assert_eq!(
            adjustment.source_id.as_deref(),
            Some("promo-shipping-native")
        );
        assert_eq!(adjustment.scope.as_deref(), Some("shipping"));
        assert_eq!(adjustment.amount, "4.99");
        assert_eq!(adjustment.currency_code, "EUR");
        assert!(
            adjustment
                .metadata
                .contains("\"campaign\":\"native-operator\"")
        );
        assert!(adjustment.metadata.contains("\"scope\":\"shipping\""));
    }

    #[tokio::test]
    async fn preview_cart_promotion_native_with_context_rejects_missing_line_item_target() {
        let db = setup_test_db().await;
        let app = test_app_context(db);
        let tenant = test_tenant();
        let auth = auth_with_permissions(tenant.id, vec![Permission::ORDERS_READ]);

        let error = preview_cart_promotion_native_with_context(
            &app,
            &auth,
            &tenant,
            None,
            "promotion-fixture",
            uuid::Uuid::new_v4().to_string(),
            CommerceCartPromotionDraft {
                kind: CommerceCartPromotionKind::FixedDiscount,
                scope: CommerceCartPromotionScope::LineItem,
                line_item_id: String::new(),
                source_id: "promo-line-item".to_string(),
                discount_percent: String::new(),
                amount: "3.00".to_string(),
                metadata_json: String::new(),
            },
        )
        .await
        .expect_err("line item scope must require line_item_id");

        assert!(
            error
                .to_string()
                .contains("line_item_id is required for line_item scope"),
            "unexpected error: {error}"
        );
    }

    #[tokio::test]
    async fn apply_cart_promotion_native_with_context_enforces_orders_update_permission() {
        let db = setup_test_db().await;
        let app = test_app_context(db.clone());
        let tenant = test_tenant();
        let auth = auth_with_permissions(tenant.id, vec![Permission::ORDERS_READ]);
        let (cart_id, _) = seed_cart_with_shipping(&db, &tenant).await;

        let error = apply_cart_promotion_native_with_context(
            &app,
            &auth,
            &tenant,
            None,
            "promotion-fixture",
            cart_id.to_string(),
            CommerceCartPromotionDraft {
                kind: CommerceCartPromotionKind::FixedDiscount,
                scope: CommerceCartPromotionScope::Shipping,
                line_item_id: String::new(),
                source_id: "promo-shipping-native".to_string(),
                discount_percent: String::new(),
                amount: "4.99".to_string(),
                metadata_json: String::new(),
            },
        )
        .await
        .expect_err("orders:update must be required");

        assert!(
            error
                .to_string()
                .contains("Permission denied: orders:update required"),
            "unexpected error: {error}"
        );
    }
}
