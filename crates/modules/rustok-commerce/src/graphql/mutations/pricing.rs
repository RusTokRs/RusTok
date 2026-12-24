use async_graphql::{Context, ErrorExtensions, Object, Result};
use rustok_api::Permission;
use rustok_api::{
    PortActor, PortContext, PortError, TenantContext, graphql::require_module_enabled,
};
use uuid::Uuid;

use rustok_cart::{CartPromotionKindRequest, CartPromotionRequest, CartPromotionScopeRequest};
use rustok_pricing_ports::{
    ApplyVariantDiscountRequest, PreviewVariantDiscountRequest, SetPriceListPercentageRuleRequest,
    SetPriceListScopeRequest, UpsertVariantPriceRequest,
};

use super::super::{MODULE_SLUG, current_tenant_scope, require_commerce_permission, types::*};
use super::helpers::*;

fn cart_promotion_port_context(
    tenant_id: Uuid,
    cart_id: Uuid,
    operation: &str,
    is_write: bool,
) -> PortContext {
    let correlation_id = format!("admin-cart-promotion:{operation}:{cart_id}");
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("rustok-commerce.graphql-admin"),
        "en",
        correlation_id.clone(),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    if is_write {
        context.with_idempotency_key(correlation_id)
    } else {
        context
    }
}

fn pricing_preview_port_context(
    tenant_id: Uuid,
    user_id: Uuid,
    variant_id: Uuid,
    channel_slug: Option<&str>,
) -> PortContext {
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(user_id.to_string()),
        "en",
        format!("admin-pricing-preview:{variant_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    channel_slug
        .map(|channel| context.clone().with_channel(channel))
        .unwrap_or(context)
}

fn pricing_write_port_context(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    user_id: Uuid,
    locale: &str,
    operation: &str,
    aggregate_id: Uuid,
    caller_key: Option<String>,
) -> Result<PortContext> {
    // Legacy callers retain one distinct invocation identity. Only an
    // explicitly repeated client key promises replay across HTTP requests.
    let key = match caller_key {
        Some(key) if key.trim().is_empty() || key.trim().len() > 191 => {
            return Err(async_graphql::Error::new(
                "Pricing idempotency key must be nonempty and bounded",
            )
            .extend_with(|_, extensions| extensions.set("code", "BAD_USER_INPUT")));
        }
        Some(key) => key,
        None => Uuid::new_v4().to_string(),
    };
    let key = rustok_pricing_ports::scoped_caller_idempotency_key(
        tenant_id,
        user_id,
        operation,
        Some(aggregate_id),
        &key,
    );
    let request = ctx.data_opt::<rustok_api::RequestContext>();
    let correlation_id = request
        .map(|request| request.correlation_id.clone())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let mut context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(user_id.to_string()),
        locale,
        correlation_id,
    )
    .with_deadline(std::time::Duration::from_secs(5))
    .with_idempotency_key(key);
    context.channel = request.and_then(|request| request.channel_slug.clone());
    context.claims.push(Permission::PRODUCTS_UPDATE.to_string());
    Ok(context)
}

fn pricing_port_graphql_error(
    context: &PortContext,
    operation: &'static str,
    error: PortError,
) -> async_graphql::Error {
    let public = rustok_pricing_ports::map_pricing_port_error(&error);
    tracing::error!(
        owner = "rustok_pricing",
        boundary = "commerce_graphql_pricing_mutation",
        correlation_id = %public.correlation_id,
        tenant_id_length = context.tenant_id.chars().count(),
        request_correlation_present = !context.correlation_id.is_empty(),
        operation,
        owner_kind = ?error.kind,
        owner_retryable = error.retryable,
        owner_code_length = error.code.chars().count(),
        owner_message_length = error.message.chars().count(),
        public_code = public.code,
        retryable = public.retryable,
        "commerce GraphQL pricing owner port failed"
    );
    async_graphql::Error::new(public.message).extend_with(|_, extensions| {
        extensions.set("code", public.code);
        extensions.set("retryable", public.retryable);
        extensions.set("correlation_id", public.correlation_id.to_string());
    })
}

// Bind the transport wait even for an externally selected owner. Only an
// explicit client key can identify a later HTTP retry of an uncertain command.
async fn pricing_write_graphql_call<T>(
    context: &PortContext,
    operation: &'static str,
    replayable: bool,
    future: impl std::future::Future<Output = std::result::Result<T, PortError>>,
) -> Result<T> {
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), future)
        .await
        .unwrap_or_else(|_| {
            Err(PortError::timeout(
                "pricing.command_timeout",
                "Pricing command outcome is unknown",
            ))
        });
    result.map_err(|mut error| {
        let uncertain = matches!(
            error.kind,
            rustok_api::PortErrorKind::Unavailable | rustok_api::PortErrorKind::Timeout
        );
        if !replayable {
            error.retryable = false;
        }
        let mut public = pricing_port_graphql_error(context, operation, error);
        if uncertain && !replayable {
            public.message =
                "Pricing command outcome could not be confirmed; refresh before retrying".into();
        }
        public
    })
}

fn admin_cart_promotion_request(
    cart_id: Uuid,
    input: &AdminCartPromotionInput,
    line_item_id: Option<Uuid>,
    metadata: serde_json::Value,
) -> Result<CartPromotionRequest> {
    let (kind, amount) = match &input.kind {
        GqlAdminCartPromotionKind::PercentageDiscount => {
            ensure_no_unused_promotion_amount(input.amount.as_deref(), "amount")?;
            (
                CartPromotionKindRequest::PercentageDiscount,
                parse_required_promotion_decimal(
                    input.discount_percent.as_deref(),
                    "discount_percent",
                )?,
            )
        }
        GqlAdminCartPromotionKind::FixedDiscount => {
            ensure_no_unused_promotion_amount(
                input.discount_percent.as_deref(),
                "discount_percent",
            )?;
            (
                CartPromotionKindRequest::FixedDiscount,
                parse_required_promotion_decimal(input.amount.as_deref(), "amount")?,
            )
        }
    };
    let scope = match &input.scope {
        GqlAdminCartPromotionScope::Cart => CartPromotionScopeRequest::Cart,
        GqlAdminCartPromotionScope::LineItem => CartPromotionScopeRequest::LineItem,
        GqlAdminCartPromotionScope::Shipping => CartPromotionScopeRequest::Shipping,
    };
    Ok(CartPromotionRequest {
        cart_id,
        line_item_id,
        scope,
        kind,
        source_id: input.source_id.clone(),
        amount,
        metadata,
    })
}

#[derive(Default)]
pub struct CommercePricingMutation;

#[Object]
impl CommercePricingMutation {
    async fn preview_admin_cart_promotion(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        cart_id: Uuid,
        input: AdminCartPromotionInput,
    ) -> Result<GqlCartPromotionPreview> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::ORDERS_READ],
            "Permission denied: orders:read required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "preview_admin_cart_promotion")?;

        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let line_item_id = validate_admin_cart_promotion_target(input.scope, input.line_item_id)?;
        let request =
            admin_cart_promotion_request(cart_id, &input, line_item_id, serde_json::Value::Null)?;
        let port_context = cart_promotion_port_context(tenant_id, cart_id, "preview", false);
        let error_context = port_context.clone();
        let preview =
            crate::graphql_runtime::cart_shipping_runtime_from_graphql_context(ctx, db.clone())
                .promotion_port(db.clone())
                .read_cart_promotion_preview(port_context, request)
                .await
                .map_err(|error| {
                    pricing_port_graphql_error(
                        &error_context,
                        "preview_admin_cart_promotion",
                        error,
                    )
                })?;

        Ok(map_cart_promotion_preview(input.scope, preview))
    }

    async fn apply_admin_cart_promotion(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        cart_id: Uuid,
        input: AdminCartPromotionInput,
    ) -> Result<GqlCart> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::ORDERS_UPDATE],
            "Permission denied: orders:update required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "apply_admin_cart_promotion")?;

        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let line_item_id = validate_admin_cart_promotion_target(input.scope, input.line_item_id)?;
        let metadata = parse_optional_metadata(input.metadata.as_deref())?;
        let request = admin_cart_promotion_request(cart_id, &input, line_item_id, metadata)?;
        let port_context = cart_promotion_port_context(tenant_id, cart_id, "apply", true);
        let error_context = port_context.clone();
        let cart =
            crate::graphql_runtime::cart_shipping_runtime_from_graphql_context(ctx, db.clone())
                .promotion_port(db.clone())
                .apply_cart_promotion(port_context, request)
                .await
                .map_err(|error| {
                    pricing_port_graphql_error(&error_context, "apply_admin_cart_promotion", error)
                })?;

        Ok(cart.into())
    }

    async fn update_admin_pricing_variant_price(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        variant_id: Uuid,
        input: UpdateAdminPricingVariantPriceInput,
        idempotency_key: Option<String>,
    ) -> Result<GqlPricingPrice> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;

        let tenant_id =
            current_tenant_scope(ctx, Some(tenant_id), "update_admin_pricing_variant_price")?;
        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let event_bus = ctx.data::<rustok_core::events::TransactionalEventBus>()?;
        let currency_code = parse_pricing_currency_code(&input.currency_code)?;
        let amount = parse_decimal(&input.amount)?;
        let compare_at_amount = parse_optional_decimal(input.compare_at_amount.as_deref())?;
        let channel_slug = normalize_pricing_channel_slug(input.channel_slug.as_deref());
        let replayable = idempotency_key.is_some();
        let port_context = pricing_write_port_context(
            ctx,
            tenant_id,
            auth.user_id,
            "en",
            "upsert-variant-price",
            variant_id,
            idempotency_key,
        )?;
        let error_context = port_context.clone();

        let writer =
            crate::graphql_runtime::selected_pricing_write_port(ctx, db.clone(), event_bus.clone())
                .ok_or_else(|| {
                    pricing_port_graphql_error(
                        &error_context,
                        "upsert_variant_price",
                        PortError::unavailable(
                            "commerce.pricing_write_provider_missing",
                            "Pricing write provider is unavailable",
                        ),
                    )
                })?;
        let price = pricing_write_graphql_call(
            &error_context,
            "upsert_variant_price",
            replayable,
            writer.upsert_variant_price(
                port_context,
                UpsertVariantPriceRequest {
                    expected_price: None,
                    variant_id,
                    price_list_id: input.price_list_id,
                    currency_code,
                    amount,
                    compare_at_amount,
                    channel_id: input.channel_id,
                    channel_slug,
                    min_quantity: input.min_quantity,
                    max_quantity: input.max_quantity,
                },
            ),
        )
        .await?;

        Ok(price.into())
    }

    async fn preview_admin_pricing_variant_discount(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        variant_id: Uuid,
        input: AdminPricingVariantDiscountInput,
    ) -> Result<GqlPricingAdjustmentPreview> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ, Permission::PRODUCTS_UPDATE],
            "Permission denied: products:read required",
        )?;

        let tenant_id = current_tenant_scope(
            ctx,
            Some(tenant_id),
            "preview_admin_pricing_variant_discount",
        )?;
        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let event_bus = ctx.data::<rustok_core::events::TransactionalEventBus>()?;
        let currency_code = parse_pricing_currency_code(&input.currency_code)?;
        let discount_percent = parse_decimal(&input.discount_percent)?;
        let channel_slug = normalize_pricing_channel_slug(input.channel_slug.as_deref());
        let port_context = pricing_preview_port_context(
            tenant_id,
            auth.user_id,
            variant_id,
            channel_slug.as_deref(),
        );
        let error_context = port_context.clone();

        let preview =
            crate::graphql_runtime::selected_pricing_read_port(ctx, db.clone(), event_bus.clone())
                .ok_or_else(|| {
                    pricing_port_graphql_error(
                        &error_context,
                        "preview_variant_discount",
                        PortError::unavailable(
                            "commerce.pricing_provider_missing",
                            "Pricing provider is unavailable",
                        ),
                    )
                })?
                .preview_variant_discount(
                    port_context,
                    PreviewVariantDiscountRequest {
                        variant_id,
                        price_list_id: input.price_list_id,
                        currency_code,
                        discount_percent,
                        channel_id: input.channel_id,
                        channel_slug,
                    },
                )
                .await
                .map_err(|error| {
                    pricing_port_graphql_error(&error_context, "preview_variant_discount", error)
                })?;

        Ok(preview.into())
    }

    async fn apply_admin_pricing_variant_discount(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        variant_id: Uuid,
        input: AdminPricingVariantDiscountInput,
        idempotency_key: Option<String>,
    ) -> Result<GqlPricingAdjustmentPreview> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;

        let tenant_id =
            current_tenant_scope(ctx, Some(tenant_id), "apply_admin_pricing_variant_discount")?;
        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let event_bus = ctx.data::<rustok_core::events::TransactionalEventBus>()?;
        let currency_code = parse_pricing_currency_code(&input.currency_code)?;
        let discount_percent = parse_decimal(&input.discount_percent)?;
        let channel_slug = normalize_pricing_channel_slug(input.channel_slug.as_deref());
        let replayable = idempotency_key.is_some();
        let port_context = pricing_write_port_context(
            ctx,
            tenant_id,
            auth.user_id,
            "en",
            "apply-variant-discount",
            variant_id,
            idempotency_key,
        )?;
        let error_context = port_context.clone();

        let writer =
            crate::graphql_runtime::selected_pricing_write_port(ctx, db.clone(), event_bus.clone())
                .ok_or_else(|| {
                    pricing_port_graphql_error(
                        &error_context,
                        "apply_variant_discount",
                        PortError::unavailable(
                            "commerce.pricing_write_provider_missing",
                            "Pricing write provider is unavailable",
                        ),
                    )
                })?;
        let preview = pricing_write_graphql_call(
            &error_context,
            "apply_variant_discount",
            replayable,
            writer.apply_variant_discount(
                port_context,
                ApplyVariantDiscountRequest {
                    expected_price: None,
                    variant_id,
                    price_list_id: input.price_list_id,
                    currency_code,
                    discount_percent,
                    channel_id: input.channel_id,
                    channel_slug,
                },
            ),
        )
        .await?;

        Ok(preview.into())
    }

    async fn update_admin_pricing_price_list_rule(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        price_list_id: Uuid,
        input: UpdateAdminPricingPriceListRuleInput,
        idempotency_key: Option<String>,
    ) -> Result<GqlActivePriceListOption> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;

        let tenant_id =
            current_tenant_scope(ctx, Some(tenant_id), "update_admin_pricing_price_list_rule")?;
        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());
        let event_bus = ctx.data::<rustok_core::events::TransactionalEventBus>()?;
        let adjustment_percent = parse_optional_decimal(input.adjustment_percent.as_deref())?;
        let replayable = idempotency_key.is_some();
        let port_context = pricing_write_port_context(
            ctx,
            tenant_id,
            auth.user_id,
            locale.as_str(),
            "set-price-list-percentage-rule",
            price_list_id,
            idempotency_key,
        )?;
        let error_context = port_context.clone();
        let writer =
            crate::graphql_runtime::selected_pricing_write_port(ctx, db.clone(), event_bus.clone())
                .ok_or_else(|| {
                    pricing_port_graphql_error(
                        &error_context,
                        "set_price_list_percentage_rule",
                        PortError::unavailable(
                            "commerce.pricing_write_provider_missing",
                            "Pricing write provider is unavailable",
                        ),
                    )
                })?;
        let option = pricing_write_graphql_call(
            &error_context,
            "set_price_list_percentage_rule",
            replayable,
            writer.set_price_list_percentage_rule(
                port_context,
                SetPriceListPercentageRuleRequest {
                    expected_list: None,
                    price_list_id,
                    adjustment_percent,
                    fallback_locale: Some(tenant.default_locale.clone()),
                },
            ),
        )
        .await?;

        Ok(option.into())
    }

    async fn update_admin_pricing_price_list_scope(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        price_list_id: Uuid,
        input: UpdateAdminPricingPriceListScopeInput,
        idempotency_key: Option<String>,
    ) -> Result<GqlActivePriceListOption> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;

        let tenant_id = current_tenant_scope(
            ctx,
            Some(tenant_id),
            "update_admin_pricing_price_list_scope",
        )?;
        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let event_bus = ctx.data::<rustok_core::events::TransactionalEventBus>()?;
        let replayable = idempotency_key.is_some();
        let port_context = pricing_write_port_context(
            ctx,
            tenant_id,
            auth.user_id,
            "en",
            "set-price-list-scope",
            price_list_id,
            idempotency_key,
        )?;
        let error_context = port_context.clone();
        let writer =
            crate::graphql_runtime::selected_pricing_write_port(ctx, db.clone(), event_bus.clone())
                .ok_or_else(|| {
                    pricing_port_graphql_error(
                        &error_context,
                        "set_price_list_scope",
                        PortError::unavailable(
                            "commerce.pricing_write_provider_missing",
                            "Pricing write provider is unavailable",
                        ),
                    )
                })?;
        let option = pricing_write_graphql_call(
            &error_context,
            "set_price_list_scope",
            replayable,
            writer.set_price_list_scope(
                port_context,
                SetPriceListScopeRequest {
                    expected_list: None,
                    price_list_id,
                    channel_id: input.channel_id,
                    channel_slug: normalize_pricing_channel_slug(input.channel_slug.as_deref()),
                },
            ),
        )
        .await?;

        Ok(option.into())
    }
}
