use leptos::prelude::*;
#[cfg(feature = "ssr")]
use serde_json::Value;
#[cfg(feature = "ssr")]
use uuid::Uuid;

#[cfg(feature = "ssr")]
use super::super::CheckoutAdjustment;
use super::super::{CheckoutCompletion, CheckoutCompletionTransportError, CompleteCheckoutRequest};
use super::native_client_error_safety::NativeClientDiagnosticContext;

#[cfg(feature = "ssr")]
const ORDER_STOREFRONT_NATIVE_OWNER: &str = "rustok_order.storefront";
#[cfg(feature = "ssr")]
const ORDER_STOREFRONT_NATIVE_BOUNDARY: &str = "order_storefront_native_transport";

pub async fn complete_checkout_server(
    request: CompleteCheckoutRequest,
) -> Result<CheckoutCompletion, CheckoutCompletionTransportError> {
    let context = NativeClientDiagnosticContext::new(&request);
    storefront_order_complete_checkout_native(request)
        .await
        .map_err(|error| {
            context.record_error(&error);
            CheckoutCompletionTransportError::ServerFn(
                "Checkout transport is temporarily unavailable".to_string(),
            )
        })
}

pub async fn fetch_order_server(
    order_id: String,
) -> Result<Option<crate::model::StorefrontOrder>, CheckoutCompletionTransportError> {
    storefront_order_fetch_native(order_id).await.map_err(|_| {
        CheckoutCompletionTransportError::ServerFn("Failed to fetch order".to_string())
    })
}

pub async fn fetch_orders_server(
    page: Option<u64>,
    per_page: Option<u64>,
    status: Option<String>,
) -> Result<crate::model::StorefrontOrdersResponse, CheckoutCompletionTransportError> {
    storefront_orders_fetch_native(page, per_page, status)
        .await
        .map_err(|_| {
            CheckoutCompletionTransportError::ServerFn("Failed to fetch orders".to_string())
        })
}

#[server(
    prefix = "/api/fn",
    endpoint = "order/fetch-one",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_order_fetch_native(
    order_id: String,
) -> Result<Option<crate::model::StorefrontOrder>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_order::ReadOrderProjectionRequest;

        let (reads, context, tenant, customer_id) = admitted_order_reads().await?;
        let Ok(order_id) = Uuid::parse_str(order_id.trim()) else {
            return Ok(None);
        };
        if order_id.is_nil() {
            return Ok(None);
        }
        let order = match reads
            .read_order_projection(
                context,
                ReadOrderProjectionRequest {
                    order_id,
                    tenant_default_locale: Some(tenant.default_locale),
                },
            )
            .await
        {
            Ok(order) => order,
            Err(error) if error.code == "order.order_not_found" => return Ok(None),
            Err(error) => return Err(order_read_error(error)),
        };
        if order.id != order_id
            || order.tenant_id != tenant.id
            || order.customer_id != Some(customer_id)
        {
            return Ok(None);
        }
        Ok(Some(map_native_order(order)))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = order_id;
        Err(ServerFnError::new("Storefront order service unavailable"))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "order/fetch-list",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_orders_fetch_native(
    page: Option<u64>,
    per_page: Option<u64>,
    status: Option<String>,
) -> Result<crate::model::StorefrontOrdersResponse, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_order::ListOrderProjectionsRequest;

        let (reads, context, tenant, customer_id) = admitted_order_reads().await?;
        let page = page.unwrap_or(1).max(1);
        let per_page = per_page.unwrap_or(20).clamp(1, 100);
        let result = reads
            .list_order_projections(
                context,
                ListOrderProjectionsRequest {
                    page,
                    per_page,
                    status,
                    customer_id: Some(customer_id),
                    tenant_default_locale: Some(tenant.default_locale),
                },
            )
            .await
            .map_err(order_read_error)?;
        if result
            .items
            .iter()
            .any(|order| order.tenant_id != tenant.id || order.customer_id != Some(customer_id))
        {
            return Err(ServerFnError::new("Storefront order service unavailable"));
        }
        Ok(crate::model::StorefrontOrdersResponse {
            items: result.items.into_iter().map(map_native_order).collect(),
            total: result.total,
            page,
            per_page,
            has_next: page.saturating_mul(per_page) < result.total,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (page, per_page, status);
        Err(ServerFnError::new("Storefront order service unavailable"))
    }
}

#[cfg(feature = "ssr")]
async fn admitted_order_reads() -> Result<
    (
        std::sync::Arc<dyn rustok_order::OrderReadPort>,
        rustok_api::PortContext,
        rustok_api::TenantContext,
        Uuid,
    ),
    ServerFnError,
> {
    use rustok_api::{AuthContext, HostRuntimeContext, PortContext, RequestContext, TenantContext};
    use rustok_commerce::graphql_runtime::CommerceOrderReadRuntime;

    let unavailable = || ServerFnError::new("Storefront order service unavailable");
    let runtime = use_context::<HostRuntimeContext>().ok_or_else(unavailable)?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|_| unavailable())?;
    let request = leptos_axum::extract::<RequestContext>()
        .await
        .map_err(|_| unavailable())?;
    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(|_| unavailable())?;
    if !auth.is_human_user_principal()
        || auth.tenant_id != tenant.id
        || request.tenant_id != tenant.id
        || auth.user_id.is_nil()
    {
        return Err(unavailable());
    }
    rustok_commerce::admit_storefront_buyer_request(
        runtime.db(),
        Some(&runtime),
        tenant.id,
        &request,
    )
    .await
    .map_err(order_read_error)?;
    let customer_id = rustok_commerce::resolve_host_storefront_customer_id(
        &runtime,
        tenant.id,
        &request,
        Some(&auth),
    )
    .await
    .map_err(order_read_error)?
    .ok_or_else(unavailable)?;
    let reads = runtime
        .shared_get::<CommerceOrderReadRuntime>()
        .ok_or_else(unavailable)?
        .order_read_port();
    let mut context = PortContext::new(
        tenant.id.to_string(),
        auth.port_actor(),
        request.locale.as_str(),
        request.correlation_id.clone(),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    if let Some(channel) = request.channel_slug.as_deref() {
        context = context.with_channel(channel);
    }
    Ok((reads, context, tenant, customer_id))
}

#[cfg(feature = "ssr")]
fn order_read_error(error: rustok_api::PortError) -> ServerFnError {
    tracing::warn!(
        owner_error_kind = ?error.kind,
        owner_code_length = error.code.len(),
        retryable = error.retryable,
        "storefront order owner read failed"
    );
    ServerFnError::new("Storefront order service unavailable")
}

#[cfg(feature = "ssr")]
fn map_native_order(order: rustok_order::OrderResponse) -> crate::model::StorefrontOrder {
    use crate::model::{StorefrontOrder, StorefrontOrderAdjustment, StorefrontOrderLineItem};
    StorefrontOrder {
        id: order.id.to_string(),
        status: order.status,
        currency_code: order.currency_code,
        subtotal_amount: order.subtotal_amount.to_string(),
        adjustment_total: order.adjustment_total.to_string(),
        shipping_total: order.shipping_total.to_string(),
        total_amount: order.total_amount.to_string(),
        tax_total: order.tax_total.to_string(),
        tax_included: order.tax_included,
        metadata: order.metadata.to_string(),
        payment_id: order.payment_id,
        payment_method: order.payment_method,
        tracking_number: order.tracking_number,
        carrier: order.carrier,
        cancellation_reason: order.cancellation_reason,
        delivered_signature: order.delivered_signature,
        created_at: order.created_at.to_rfc3339(),
        updated_at: order.updated_at.to_rfc3339(),
        confirmed_at: order.confirmed_at.map(|value| value.to_rfc3339()),
        paid_at: order.paid_at.map(|value| value.to_rfc3339()),
        shipped_at: order.shipped_at.map(|value| value.to_rfc3339()),
        delivered_at: order.delivered_at.map(|value| value.to_rfc3339()),
        cancelled_at: order.cancelled_at.map(|value| value.to_rfc3339()),
        line_items: order
            .line_items
            .into_iter()
            .map(|item| StorefrontOrderLineItem {
                id: item.id.to_string(),
                product_id: item.product_id.map(|value| value.to_string()),
                variant_id: item.variant_id.map(|value| value.to_string()),
                sku: item.sku,
                title: item.title,
                quantity: item.quantity,
                unit_price: item.unit_price.to_string(),
                total_price: item.total_price.to_string(),
                currency_code: item.currency_code,
            })
            .collect(),
        adjustments: order
            .adjustments
            .into_iter()
            .map(|item| StorefrontOrderAdjustment {
                id: item.id.to_string(),
                line_item_id: item.line_item_id.map(|value| value.to_string()),
                source_type: item.source_type,
                source_id: item.source_id,
                amount: item.amount.to_string(),
                currency_code: item.currency_code,
            })
            .collect(),
    }
}

#[server(prefix = "/api/fn", endpoint = "order/complete-checkout")]
async fn storefront_order_complete_checkout_native(
    request: CompleteCheckoutRequest,
) -> Result<CheckoutCompletion, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_commerce::services::storefront_staged_checkout_runtime;
        use rustok_commerce::storefront_checkout_runtime::{
            StorefrontCheckoutCompletionCommand, StorefrontCheckoutRuntime,
        };
        use rustok_core::events::TransactionalEventBus;
        use rustok_payment::providers::PaymentProviderRegistry;
        use rustok_product::ProductCatalogReadRuntime;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                tracing::error!(
                    operation = "complete_storefront_checkout",
                    dependency = "TransactionalEventBus",
                    "native checkout runtime dependency is missing"
                );
                ServerFnError::new("Checkout service is temporarily unavailable")
            })?;
        let payment_provider_registry = runtime_ctx
            .shared_get::<PaymentProviderRegistry>()
            .unwrap_or_else(PaymentProviderRegistry::with_manual_provider);
        let product_catalog_read_runtime = runtime_ctx
            .shared_get::<ProductCatalogReadRuntime>()
            .ok_or_else(|| {
                tracing::error!(
                    operation = "complete_storefront_checkout",
                    dependency = "ProductCatalogReadRuntime",
                    "native checkout runtime dependency is missing"
                );
                ServerFnError::new("Checkout service is temporarily unavailable")
            })?;
        let runtime =
            StorefrontCheckoutRuntime::from_host_shipping_option_reader(&runtime_ctx, event_bus)
                .with_product_catalog_read_runtime(product_catalog_read_runtime.clone())
                .with_host_customer_read_port(&runtime_ctx)
                .with_host_pricing_read_port(&runtime_ctx)
                .with_host_region_read_port(&runtime_ctx)
                .with_host_checkout_inventory(&runtime_ctx)
                .with_host_order_compensation_port(&runtime_ctx)
                .with_host_payment_compensation_port(&runtime_ctx)
                .with_host_stored_channel_admission(Some(&runtime_ctx));
        let request_context = leptos_axum::extract::<rustok_api::RequestContext>()
            .await
            .map_err(|error| native_context_error("extract_request_context", error))?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(|error| native_context_error("extract_tenant_context", error))?;
        let auth = leptos_axum::extract::<rustok_api::OptionalAuthContext>()
            .await
            .map_err(|error| native_context_error("extract_auth_context", error))?;
        let cart_id = Uuid::parse_str(request.cart_id.trim())
            .map_err(|_| ServerFnError::new("Checkout request is invalid"))?;
        let idempotency_key = request.idempotency_key.trim().to_string();
        if idempotency_key.is_empty() || idempotency_key.len() > 191 {
            return Err(ServerFnError::new("Checkout request is invalid"));
        }
        let metadata = request
            .owner_metadata()
            .map_err(|_| ServerFnError::new("Checkout details are invalid"))?;
        let create_fulfillment = request.metadata.create_fulfillment;
        let correlation_id = Uuid::new_v4();

        let completion =
            storefront_staged_checkout_runtime::complete_storefront_checkout_with_product_runtime(
                &runtime,
                payment_provider_registry,
                product_catalog_read_runtime,
                &tenant,
                &request_context,
                auth,
                idempotency_key,
                StorefrontCheckoutCompletionCommand {
                    cart_id,
                    create_fulfillment,
                    metadata,
                },
            )
            .await
            .map_err(|error| {
                native_checkout_runtime_error(&request_context, tenant.id, correlation_id, error)
            })?;

        Ok(map_checkout_completion(completion))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = request;
        Err(ServerFnError::new("Checkout service is unavailable"))
    }
}

#[cfg(feature = "ssr")]
fn native_context_error<E>(operation: &'static str, _error: E) -> ServerFnError {
    let error_type = std::any::type_name::<E>();
    tracing::error!(
        error_type,
        owner = ORDER_STOREFRONT_NATIVE_OWNER,
        owner_operation = operation,
        code = "order.storefront_context_unavailable",
        boundary = ORDER_STOREFRONT_NATIVE_BOUNDARY,
        "native checkout request context extraction failed"
    );
    ServerFnError::new("Checkout request context is unavailable")
}

#[cfg(feature = "ssr")]
fn native_checkout_runtime_error(
    request_context: &rustok_api::RequestContext,
    tenant_id: Uuid,
    correlation_id: Uuid,
    error: rustok_commerce::services::storefront_staged_checkout_runtime::StorefrontStagedCheckoutRuntimeError,
) -> ServerFnError {
    let error_type = std::any::type_name_of_val(&error);
    let public_code = error.public_code();
    let public_message = error.public_message();
    let public_retryable = error.retryable();
    tracing::error!(
        error_type,
        owner = ORDER_STOREFRONT_NATIVE_OWNER,
        owner_operation = "complete_storefront_checkout",
        correlation_id = %correlation_id,
        tenant_id_non_nil = !tenant_id.is_nil(),
        channel_id_present = request_context.channel_id.is_some(),
        channel_id_non_nil = ?request_context.channel_id.map(|value| !value.is_nil()),
        channel_slug_present = request_context.channel_slug.is_some(),
        channel_slug_length = ?request_context.channel_slug.as_ref().map(|value| value.chars().count()),
        locale_present = !request_context.locale.trim().is_empty(),
        locale_length = request_context.locale.chars().count(),
        public_code = %public_code,
        public_retryable,
        code = "order.storefront_checkout_runtime_failed",
        boundary = ORDER_STOREFRONT_NATIVE_BOUNDARY,
        "order storefront checkout runtime failed"
    );
    ServerFnError::new(format!("{public_code}: {public_message}"))
}

#[cfg(feature = "ssr")]
fn map_checkout_completion(
    value: rustok_commerce::dto::CompleteCheckoutResponse,
) -> CheckoutCompletion {
    let adjustments = value
        .order
        .adjustments
        .into_iter()
        .map(|adjustment| CheckoutAdjustment {
            id: adjustment.id.to_string(),
            line_item_id: adjustment.line_item_id.map(|value| value.to_string()),
            source_type: adjustment.source_type,
            source_id: adjustment.source_id,
            scope: adjustment
                .metadata
                .get("scope")
                .and_then(Value::as_str)
                .map(str::to_string),
            amount: adjustment.amount.normalize().to_string(),
            currency_code: adjustment.currency_code,
            metadata: adjustment.metadata.to_string(),
        })
        .collect::<Vec<_>>();

    CheckoutCompletion {
        order_id: value.order.id.to_string(),
        order_status: value.order.status,
        currency_code: value.order.currency_code,
        shipping_total: value.order.shipping_total.normalize().to_string(),
        adjustment_total: value.order.adjustment_total.normalize().to_string(),
        total_amount: value.order.total_amount.normalize().to_string(),
        adjustments,
        payment_collection_id: value.payment_collection.id.to_string(),
        payment_collection_status: value.payment_collection.status,
        fulfillment_count: value.fulfillments.len() as u64,
        context_locale: value.context.locale,
        context_currency_code: value.context.currency_code,
    }
}
