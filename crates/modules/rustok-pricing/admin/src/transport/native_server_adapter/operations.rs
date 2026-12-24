#![allow(unused_imports, clippy::empty_line_after_outer_attr)]
use leptos::prelude::*;
use rustok_api::{AuthContext, HostRuntimeContext, Permission, TenantContext};
use std::str::FromStr;
use uuid::Uuid;

use super::context::*;
use super::mappers::*;
use crate::core::{parse_optional_uuid_string, sanitize_channel_slug, text_or_none};
use crate::model::{
    PricingAdjustmentPreview, PricingChannelOption, PricingDiscountDraft, PricingPriceDraft,
    PricingPriceListOption, PricingPriceListRuleDraft, PricingPriceListScopeDraft,
};

#[cfg(feature = "ssr")]
pub(crate) async fn list_admin_products_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &AuthContext,
    tenant: &TenantContext,
    request_context: &rustok_api::RequestContext,
    locale: String,
    search: Option<String>,
    status: Option<String>,
) -> Result<crate::model::PricingProductList, ServerFnError> {
    use rustok_pricing_ports::AdminProductPricingListRequest;
    ensure_permission(
        &auth.permissions,
        &[Permission::PRODUCTS_LIST],
        "products:list required",
    )?;

    let requested_locale =
        resolve_requested_locale(Some(locale), None, tenant.default_locale.as_str());
    let status = status
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| match value {
            "ACTIVE" => rustok_product_ports::ProductStatus::Active,
            "ARCHIVED" => rustok_product_ports::ProductStatus::Archived,
            _ => rustok_product_ports::ProductStatus::Draft,
        });
    let owner = selected_pricing_read_port(app_ctx)?;
    let context = pricing_admin_read_context(tenant, auth, request_context, &requested_locale)?;
    let data = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        owner.list_admin_product_pricing(
            context,
            AdminProductPricingListRequest {
                fallback_locale: Some(tenant.default_locale.clone()),
                search,
                status,
                page: 1,
                per_page: 24,
            },
        ),
    )
    .await
    .map_err(|_| ServerFnError::new("Pricing catalog temporarily unavailable"))?
    .map_err(|error| {
        ServerFnError::new(rustok_pricing_ports::map_pricing_port_error(&error).to_string())
    })?;
    let ids = data
        .items
        .iter()
        .map(|item| item.id)
        .collect::<std::collections::BTreeSet<_>>();
    if data.page != 1
        || data.per_page != 24
        || ids.len() != data.items.len()
        || ids.len() > 24
        || ids.iter().any(Uuid::is_nil)
        || data.total < ids.len() as u64
        || status.is_some_and(|status| data.items.iter().any(|item| item.status != status))
    {
        return Err(ServerFnError::new("Pricing Product list is inconsistent"));
    }

    Ok(map_native_list(data))
}

#[cfg(feature = "ssr")]
pub(crate) async fn update_variant_price_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: &rustok_api::RequestContext,
    variant_id: String,
    payload: PricingPriceDraft,
) -> Result<(), ServerFnError> {
    use rustok_api::Permission;
    use rustok_pricing_ports::UpsertVariantPriceRequest;

    ensure_permission(
        &auth.permissions,
        &[Permission::PRODUCTS_UPDATE],
        "products:update required",
    )?;

    let variant_id = parse_product_id(&variant_id)?;
    let currency_code = parse_required_currency_code(payload.currency_code)?;
    let amount = parse_decimal(&payload.amount, "amount")?;
    let compare_at_amount =
        parse_optional_decimal(&payload.compare_at_amount, "compare_at_amount")?;
    let price_list_id = parse_optional_uuid(&payload.price_list_id, "price_list_id")?;
    let channel_id = parse_optional_uuid(&payload.channel_id, "channel_id")?;
    let channel_slug = sanitize_channel_slug(text_or_none(payload.channel_slug));
    let min_quantity = parse_optional_quantity(&payload.min_quantity, "min_quantity")?;
    let max_quantity = parse_optional_quantity(&payload.max_quantity, "max_quantity")?;

    let context = pricing_admin_write_context(tenant, auth, request_context, channel_slug.clone())?;
    let port = selected_pricing_write_port(app_ctx)?;
    let saved = pricing_admin_write_call(port.upsert_variant_price(
        context,
        UpsertVariantPriceRequest {
            expected_price: None,
            variant_id,
            price_list_id,
            currency_code: currency_code.clone(),
            amount,
            compare_at_amount,
            channel_id,
            channel_slug: channel_slug.clone(),
            min_quantity,
            max_quantity,
        },
    ))
    .await?;
    if saved.currency_code != currency_code
        || saved.amount != amount
        || saved.compare_at_amount != compare_at_amount
        || saved.price_list_id != price_list_id
        || saved.min_quantity != min_quantity
        || saved.max_quantity != max_quantity
        || !pricing_write_scope_matches(
            channel_id,
            channel_slug.as_deref(),
            price_list_id.is_some(),
            saved.channel_id,
            saved.channel_slug.as_deref(),
        )
    {
        return Err(ServerFnError::new("Pricing price result is inconsistent"));
    }
    Ok(())
}

#[cfg(feature = "ssr")]
pub(crate) async fn preview_variant_discount_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: &rustok_api::RequestContext,
    variant_id: String,
    payload: PricingDiscountDraft,
) -> Result<PricingAdjustmentPreview, ServerFnError> {
    use rustok_api::Permission;
    use rustok_pricing_ports::PreviewVariantDiscountRequest;

    ensure_permission(
        &auth.permissions,
        &[Permission::PRODUCTS_READ, Permission::PRODUCTS_UPDATE],
        "products:read required",
    )?;

    let variant_id = parse_product_id(&variant_id)?;
    let currency_code = parse_required_currency_code(payload.currency_code)?;
    let discount_percent = parse_decimal(&payload.discount_percent, "discount_percent")?;
    let price_list_id = parse_optional_uuid(&payload.price_list_id, "price_list_id")?;
    let channel_id = parse_optional_uuid(&payload.channel_id, "channel_id")?;
    let channel_slug = sanitize_channel_slug(text_or_none(payload.channel_slug));
    let mut context =
        pricing_admin_read_context(tenant, auth, request_context, &request_context.locale)?;
    // Explicit selectors never inherit the host's other half.
    if channel_id.is_some() || channel_slug.is_some() {
        context.channel = channel_slug.clone();
    }
    selected_pricing_read_port(app_ctx)?
        .preview_variant_discount(context, PreviewVariantDiscountRequest {
            variant_id, price_list_id, currency_code, discount_percent, channel_id, channel_slug,
        }).await.map(map_adjustment_preview).map_err(|error| {
            tracing::warn!(boundary = "pricing_admin_native_preview", kind = ?error.kind, retryable = error.retryable,
                code_length = error.code.len(), "pricing preview was refused");
            ServerFnError::new(rustok_pricing_ports::map_pricing_port_error(&error).to_string())
        })
}

#[cfg(feature = "ssr")]
pub(crate) async fn apply_variant_discount_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: &rustok_api::RequestContext,
    variant_id: String,
    payload: PricingDiscountDraft,
) -> Result<PricingAdjustmentPreview, ServerFnError> {
    use rustok_api::Permission;
    use rustok_pricing_ports::ApplyVariantDiscountRequest;

    ensure_permission(
        &auth.permissions,
        &[Permission::PRODUCTS_UPDATE],
        "products:update required",
    )?;

    let variant_id = parse_product_id(&variant_id)?;
    let currency_code = parse_required_currency_code(payload.currency_code)?;
    let discount_percent = parse_decimal(&payload.discount_percent, "discount_percent")?;
    let price_list_id = parse_optional_uuid(&payload.price_list_id, "price_list_id")?;
    let channel_id = parse_optional_uuid(&payload.channel_id, "channel_id")?;
    let channel_slug = sanitize_channel_slug(text_or_none(payload.channel_slug));
    let context = pricing_admin_write_context(tenant, auth, request_context, channel_slug.clone())?;
    let port = selected_pricing_write_port(app_ctx)?;
    let preview = pricing_admin_write_call(port.apply_variant_discount(
        context,
        ApplyVariantDiscountRequest {
            expected_price: None,
            variant_id,
            price_list_id,
            currency_code: currency_code.clone(),
            discount_percent,
            channel_id,
            channel_slug: channel_slug.clone(),
        },
    ))
    .await?;
    if preview.currency_code != currency_code
        || preview.price_list_id != price_list_id
        || preview.adjustment_percent != discount_percent
        || !pricing_write_scope_matches(
            channel_id,
            channel_slug.as_deref(),
            price_list_id.is_some(),
            preview.channel_id,
            preview.channel_slug.as_deref(),
        )
    {
        return Err(ServerFnError::new(
            "Pricing discount result is inconsistent",
        ));
    }
    Ok(map_adjustment_preview(preview))
}

#[cfg(feature = "ssr")]
pub(crate) async fn list_admin_channel_options_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &AuthContext,
    tenant: &TenantContext,
    request: &rustok_api::RequestContext,
) -> Result<Vec<PricingChannelOption>, ServerFnError> {
    use rustok_channel_ports::{CHANNEL_ADMIN_OPTIONS_READ_CLAIM, ChannelAdminOptionsReadPort};
    use std::{sync::Arc, time::Duration};

    ensure_permission(
        &auth.permissions,
        &[Permission::PRODUCTS_LIST, Permission::PRODUCTS_READ],
        "products:list or products:read required",
    )?;
    let mut context = pricing_admin_read_context(tenant, auth, request, &request.locale)?;
    // This tenant directory is not scoped to the current route channel. Never
    // forward user scopes; the dedicated grant follows the trusted RBAC check.
    context.channel = None;
    context.claims = vec![CHANNEL_ADMIN_OPTIONS_READ_CLAIM.into()];

    let unavailable = || ServerFnError::new("Pricing channel directory is temporarily unavailable");
    let provider = app_ctx
        .shared_get::<Arc<dyn ChannelAdminOptionsReadPort>>()
        .ok_or_else(unavailable)?;
    let rows = tokio::time::timeout(
        Duration::from_secs(2),
        provider.list_admin_channel_options(context),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|error| {
        tracing::warn!(kind = ?error.kind, "Pricing admin channel directory failed");
        unavailable()
    })?;
    Ok(rows.into_iter().map(map_channel_option).collect())
}

#[cfg(feature = "ssr")]

pub(crate) async fn list_active_price_lists_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: &rustok_api::RequestContext,
    channel_id: Option<String>,
    channel_slug: Option<String>,
) -> Result<Vec<PricingPriceListOption>, ServerFnError> {
    use rustok_api::Permission;
    use rustok_pricing_ports::ActivePriceListProjectionRequest;

    ensure_permission(
        &auth.permissions,
        &[Permission::PRODUCTS_LIST, Permission::PRODUCTS_READ],
        "products:list or products:read required",
    )?;
    if auth.tenant_id != tenant.id || request_context.tenant_id != tenant.id {
        return Err(ServerFnError::new("Pricing request tenant is inconsistent"));
    }

    let requested_locale = resolve_requested_locale(
        None,
        Some(request_context.locale.as_str()),
        tenant.default_locale.as_str(),
    );
    let channel_id = parse_optional_uuid_string(channel_id, "channel_id")
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    let explicit_scope = channel_id.is_some() || channel_slug.is_some();
    let selected_channel_id = if explicit_scope {
        channel_id
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| ServerFnError::new("Invalid channel_id"))?
    } else {
        request_context.channel_id
    };
    let selected_channel_slug = if explicit_scope {
        channel_slug.map(|slug| slug.trim().to_ascii_lowercase())
    } else {
        request_context.channel_slug.clone()
    };
    let mut port_context =
        pricing_admin_read_context(tenant, auth, request_context, &requested_locale)?;
    // Explicit ID-only/slug-only requests must not borrow the host's other selector half.
    port_context.channel = selected_channel_slug.clone();
    let port = selected_pricing_read_port(app_ctx)?;
    let items = port
        .list_active_price_list_projections(
            port_context,
            ActivePriceListProjectionRequest {
                channel_id: selected_channel_id,
                channel_slug: selected_channel_slug,
                fallback_locale: Some(tenant.default_locale.clone()),
            },
        )
        .await
        .map_err(|error| {
            ServerFnError::new(rustok_pricing_ports::map_pricing_port_error(&error).to_string())
        })?;
    Ok(items
        .into_iter()
        .map(|item| PricingPriceListOption {
            id: item.price_list_id.to_string(),
            name: item.title,
            list_type: item.list_type,
            channel_id: item.channel_id.map(|id| id.to_string()),
            channel_slug: item.channel_slug,
            rule_kind: item.rule_kind,
            adjustment_percent: item
                .adjustment_percent
                .map(|value| value.normalize().to_string()),
        })
        .collect())
}

#[cfg(feature = "ssr")]
pub(crate) async fn update_price_list_rule_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: &rustok_api::RequestContext,
    price_list_id: String,
    payload: PricingPriceListRuleDraft,
) -> Result<PricingPriceListOption, ServerFnError> {
    use rustok_api::Permission;
    use rustok_pricing_ports::SetPriceListPercentageRuleRequest;

    ensure_permission(
        &auth.permissions,
        &[Permission::PRODUCTS_UPDATE],
        "products:update required",
    )?;

    let price_list_id = Uuid::parse_str(price_list_id.trim())
        .map_err(|_| ServerFnError::new("Invalid price_list_id"))?;
    let adjustment_percent =
        parse_optional_decimal(&payload.adjustment_percent, "adjustment_percent")?;
    let context = pricing_admin_write_context(tenant, auth, request_context, None)?;
    let port = selected_pricing_write_port(app_ctx)?;
    let option = pricing_admin_write_call(port.set_price_list_percentage_rule(
        context,
        SetPriceListPercentageRuleRequest {
            expected_list: None,
            price_list_id,
            adjustment_percent,
            fallback_locale: Some(tenant.default_locale.clone()),
        },
    ))
    .await?;
    if option.id != price_list_id
        || option.adjustment_percent != adjustment_percent
        || option.rule_kind.as_deref() != adjustment_percent.map(|_| "percentage_discount")
    {
        return Err(ServerFnError::new(
            "Pricing Price List result is inconsistent",
        ));
    }
    Ok(map_native_price_list_option(option))
}

#[cfg(feature = "ssr")]
pub(crate) async fn update_price_list_scope_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    request_context: &rustok_api::RequestContext,
    price_list_id: String,
    payload: PricingPriceListScopeDraft,
) -> Result<PricingPriceListOption, ServerFnError> {
    use rustok_api::Permission;
    use rustok_pricing_ports::SetPriceListScopeRequest;

    ensure_permission(
        &auth.permissions,
        &[Permission::PRODUCTS_UPDATE],
        "products:update required",
    )?;

    let price_list_id = Uuid::parse_str(price_list_id.trim())
        .map_err(|_| ServerFnError::new("Invalid price_list_id"))?;
    let channel_id = parse_optional_uuid(&payload.channel_id, "channel_id")?;
    let channel_slug = sanitize_channel_slug(text_or_none(payload.channel_slug));
    let context = pricing_admin_write_context(tenant, auth, request_context, channel_slug.clone())?;
    let port = selected_pricing_write_port(app_ctx)?;
    let option = pricing_admin_write_call(port.set_price_list_scope(
        context,
        SetPriceListScopeRequest {
            expected_list: None,
            price_list_id,
            channel_id,
            channel_slug: channel_slug.clone(),
        },
    ))
    .await?;
    if option.id != price_list_id
        || !pricing_write_scope_matches(
            channel_id,
            channel_slug.as_deref(),
            false,
            option.channel_id,
            option.channel_slug.as_deref(),
        )
    {
        return Err(ServerFnError::new(
            "Pricing Price List result is inconsistent",
        ));
    }
    Ok(map_native_price_list_option(option))
}

/// Explicit channel selectors must be echoed. A price-list quote/write may
/// inherit the verified list scope when both selectors are absent; clearing
/// a Price List scope and unscoped base writes cannot.
#[cfg(feature = "ssr")]
fn pricing_write_scope_matches(
    requested_id: Option<Uuid>,
    requested_slug: Option<&str>,
    inherit_list: bool,
    resolved_id: Option<Uuid>,
    resolved_slug: Option<&str>,
) -> bool {
    if requested_id.is_none() && requested_slug.is_none() && !inherit_list {
        return resolved_id.is_none() && resolved_slug.is_none();
    }
    requested_id.is_none_or(|id| resolved_id == Some(id))
        && requested_slug.is_none_or(|slug| resolved_slug == Some(slug))
        && resolved_id.is_none_or(|id| !id.is_nil())
        && resolved_slug.is_none_or(|slug| !slug.trim().is_empty())
}
