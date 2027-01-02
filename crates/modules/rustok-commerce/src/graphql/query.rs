use self::cart_read_boundary::contextual_cart_storefront_port;
use self::{rustok_fulfillment_shim as rustok_fulfillment, rustok_pricing_shim as rustok_pricing};
use super::query_error_boundary::{
    BoundaryError, order_query_port_error, payment_query_port_error,
};
use crate::graphql::product_catalog::storefront_catalog_locale;
use async_graphql::{Context, FieldError, Json, MaybeUndefined, Object, Result};
use rustok_api::Permission;
use rustok_api::locale_tags_match;
use rustok_api::{
    AuthContext, RequestContext, TenantContext,
    graphql::{GraphQLError, GraphqlRuntimeInputs, require_module_enabled},
};
use rustok_cart_ports::CartStorefrontReadRequest;
use rustok_channel_ports::{CHANNEL_PUBLIC_OPTIONS_READ_CLAIM, ChannelPublicOptionsReadPort};
use rustok_customer::read_customer_projection_by_user;
use rustok_fulfillment::FulfillmentService;
use rustok_fulfillment_ports::{
    ListAllShippingOptionProjectionsRequest, ListShippingOptionProjectionsRequest,
    ReadShippingOptionProjectionRequest,
};
use rustok_order_ports::{
    ListOrderChangeProjectionsRequest, ListOrderProjectionsRequest,
    ListOrderReturnProjectionsRequest, OrderReadPort, OrderResponse,
    ReadOrderChangeProjectionRequest, ReadOrderProjectionRequest, ReadOrderReturnProjectionRequest,
    validate_order_change_projection_page, validate_order_change_projection_response,
    validate_order_projection_page, validate_order_projection_response,
    validate_order_return_projection_page, validate_order_return_projection_response,
};
use rustok_payment_ports::{
    LatestPaymentCollectionByOrderRequest, ListPaymentCollectionProjectionsRequest,
    ListRefundProjectionsRequest, ListRefundsByOrderRequest,
    ReadPaymentCollectionProjectionRequest, ReadRefundProjectionRequest,
    ReusablePaymentCollectionByCartRequest, validate_latest_payment_collection_response,
    validate_payment_collection_projection_page, validate_payment_collection_projection_response,
    validate_payment_order_refund_page, validate_refund_projection_page,
    validate_refund_projection_response,
};
use rustok_pricing::{
    ActivePriceListProjectionRequest, AdminProductPricingProjectionRequest, PricingReadPort,
    ResolveProductPricesRequest, StorefrontProductPricingListRequest,
    StorefrontProductPricingProjectionRequest, selected_pricing_query_port,
};
use rustok_region_ports::RegionListRequest;
use rustok_telemetry::metrics;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    CommerceError, ShippingProfileService, StoreContextService,
    graphql::{
        mutations::catalog::{product_command_port, product_command_port_error},
        product_mutation_actor,
    },
    storefront_channel::{
        is_metadata_visible_for_public_channel, public_channel_slug_from_request,
    },
    storefront_shipping::{
        enrich_cart_delivery_groups_from_options, is_shipping_option_compatible_with_profiles,
        load_cart_shipping_profile_slugs,
    },
};

use super::{
    MODULE_SLUG, PRODUCT_MODULE_SLUG, current_tenant_scope, product_query_tenant,
    require_commerce_permission, types::*,
};

#[derive(Default)]
pub struct CommerceQuery;

// Resolve the already selected owner and trusted request context directly.
fn order_query_read_port(ctx: &Context<'_>) -> std::sync::Arc<dyn OrderReadPort> {
    crate::graphql_runtime::order_read_runtime_from_context(ctx).order_read_port()
}

fn order_query_context(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    explicit_locale: Option<&str>,
    operation: &'static str,
    resource_id: Uuid,
) -> rustok_api::PortContext {
    let auth = ctx.data_opt::<AuthContext>();
    let request = ctx.data_opt::<RequestContext>();
    let mut context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        auth.map(|auth| rustok_api::PortActor::user(auth.user_id.to_string()))
            .unwrap_or_else(|| {
                rustok_api::PortActor::service("rustok-commerce.graphql-order-query")
            }),
        explicit_locale
            .or_else(|| request.map(|request| request.locale.as_str()))
            .unwrap_or("und"),
        format!("commerce-graphql-order:{operation}:{resource_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    if let Some(auth) = auth {
        for permission in &auth.permissions {
            context = context.with_claim(permission.to_string());
        }
    }
    if let Some(channel) = request.and_then(|request| request.channel_slug.as_deref()) {
        context = context.with_channel(channel);
    }
    context
}

fn payment_query_context(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    operation: &'static str,
    resource_id: Uuid,
) -> rustok_api::PortContext {
    let auth = ctx.data_opt::<AuthContext>();
    let request = ctx.data_opt::<RequestContext>();
    let mut context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        auth.map(|auth| rustok_api::PortActor::user(auth.user_id.to_string()))
            .unwrap_or_else(|| {
                rustok_api::PortActor::service("rustok-commerce.graphql-payment-query")
            }),
        request
            .map(|request| request.locale.as_str())
            .filter(|locale| !locale.trim().is_empty())
            .unwrap_or("und"),
        format!("commerce-graphql-payment:{operation}:{resource_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    if let Some(auth) = auth {
        context.claims = auth.scopes.clone();
        context
            .claims
            .extend(auth.permissions.iter().map(ToString::to_string));
    }
    if let Some(channel) = request.and_then(|request| request.channel_slug.as_deref()) {
        context = context.with_channel(channel);
    }
    context
}

fn shipping_option_graphql_read_port_context(
    tenant_id: Uuid,
    operation: &'static str,
    locale: &str,
    channel: Option<&str>,
    resource_id: Option<Uuid>,
    actor: rustok_api::PortActor,
) -> rustok_api::PortContext {
    let resource = resource_id
        .map(|id| id.to_string())
        .unwrap_or_else(|| tenant_id.to_string());
    let context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        actor,
        locale,
        format!("commerce-graphql-shipping-options:{operation}:{resource}"),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    channel
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| context.clone().with_channel(value))
        .unwrap_or(context)
}

fn product_schema_read_port_context(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    actor: rustok_api::PortActor,
    locale: &str,
    operation: &'static str,
) -> rustok_api::PortContext {
    let context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        actor,
        locale,
        format!("commerce-graphql-product-schema:{operation}:{tenant_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    ctx.data_opt::<RequestContext>()
        .and_then(|request| request.channel_slug.as_deref())
        .map(str::trim)
        .filter(|channel| !channel.is_empty())
        .map(|channel| context.clone().with_channel(channel))
        .unwrap_or(context)
}

fn product_schema_read_port(
    ctx: &Context<'_>,
    context: &rustok_api::PortContext,
    operation: &'static str,
) -> Result<std::sync::Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>> {
    crate::graphql_runtime::selected_product_schema_read_port(ctx).ok_or_else(|| {
        FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
            context,
            rustok_api::PortError::unavailable(
                "product.schema_read_unavailable",
                "product schema directory is unavailable",
            ),
            operation,
        ))
    })
}

#[Object]
impl CommerceQuery {
    /// Exact Shop address for each enabled site language, from the admitted Web routing profile.
    async fn storefront_shop_routes(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Vec<crate::storefront_shop_routes::ShopLocaleRoute>> {
        use crate::storefront_shop_routes::{read_shop_routes, shop_route_channel_admitted};
        rustok_api::graphql::require_modules_enabled(ctx, &[MODULE_SLUG, PRODUCT_MODULE_SLUG])
            .await?;
        let tenant = ctx.data::<TenantContext>()?;
        let request = ctx.data::<RequestContext>()?;
        let host = ctx
            .data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
            .map(|inputs| inputs.host());
        if !tenant.is_active
            || ctx
                .data_opt::<AuthContext>()
                .is_some_and(|auth| auth.tenant_id != tenant.id)
            || !shop_route_channel_admitted(host, tenant.id, request)
                .await
                .map_err(|_| {
                    <FieldError as GraphQLError>::internal_error(
                        "Shop availability could not be verified",
                    )
                })?
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Shop is not available",
            ));
        }
        let policy = ctx.data::<rustok_api::SiteLocaleAdmission>()?;
        let locales: Vec<_> = policy.enabled_locales().map(str::to_owned).collect();
        let selected = ctx
            .data_opt::<rustok_api::ChannelContext>()
            .filter(|channel| {
                Some(channel.id) == request.channel_id
                    && Some(channel.slug.as_str()) == request.channel_slug.as_deref()
            });
        if request.channel_id.is_some() && selected.is_none() {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Shop channel is unavailable",
            ));
        }
        read_shop_routes(host, tenant.id, &locales, selected)
            .await
            .map_err(|_| {
                <FieldError as GraphQLError>::internal_error("Shop addresses are unavailable")
            })
    }

    /// Owner-consistent planning through the host-selected Product command provider.
    async fn preview_product_variant_axes(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        product_id: Uuid,
        input: SetVariantAxesInputObject,
    ) -> Result<GqlVariantAxesPreview> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let (_, actor_id) = product_mutation_actor(ctx)?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = ctx
            .data_opt::<RequestContext>()
            .map(|request| request.locale.as_str())
            .unwrap_or(tenant.default_locale.as_str());
        let mut context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(actor_id.to_string()),
            locale,
            "preview_variant_axes",
        );
        for permission in &ctx.data::<AuthContext>()?.permissions {
            context = context.with_claim(permission.to_string());
        }
        let preview = product_command_port(ctx, &context, "preview_variant_axes")?
            .preview_variant_axes(context.clone(), product_id, input.into())
            .await
            .map_err(|error| product_command_port_error(&context, error, "preview_variant_axes"))?;
        Ok(preview.into())
    }

    /// Pricing-authoritative admin product detail.
    ///
    /// Use this root when the caller needs raw scoped price rows or effective
    /// prices for an explicit currency/region/price-list/channel/quantity context.
    #[allow(clippy::too_many_arguments)]
    async fn admin_pricing_product(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
        locale: Option<String>,
        currency_code: Option<String>,
        region_id: Option<Uuid>,
        price_list_id: Option<Uuid>,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
        quantity: Option<i32>,
    ) -> Result<Option<GqlPricingProductDetail>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;

        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let tenant = ctx.data::<TenantContext>()?;
        let request_context = ctx.data_opt::<RequestContext>();
        let requested_locale =
            resolve_commerce_graphql_locale(ctx, locale.as_deref(), tenant.default_locale.as_str());
        let explicit_channel = channel_id.is_some() || channel_slug.is_some();
        let selected_channel_id = if explicit_channel {
            channel_id
        } else {
            request_context.and_then(|item| item.channel_id)
        };
        let selected_channel_slug = if explicit_channel {
            normalize_pricing_channel_slug(channel_slug.as_deref())
        } else {
            request_context
                .and_then(|item| normalize_pricing_channel_slug(item.channel_slug.as_deref()))
        };
        let resolution_context = build_pricing_resolution_context(
            currency_code,
            region_id,
            price_list_id,
            selected_channel_id,
            selected_channel_slug.clone(),
            quantity,
        )?;
        let pricing_read_port = selected_pricing_query_port(ctx)?;
        let detail = match pricing_read_port
            .read_admin_product_pricing_projection(
                pricing_admin_product_port_context(
                    tenant_id,
                    ctx.data_opt::<AuthContext>(),
                    request_context,
                    requested_locale.as_str(),
                    resolution_context.as_ref(),
                    id,
                ),
                AdminProductPricingProjectionRequest {
                    product_id: id,
                    fallback_locale: Some(tenant.default_locale.clone()),
                    selected_price_list_id: resolution_context
                        .as_ref()
                        .and_then(|context| context.price_list_id),
                },
            )
            .await
        {
            Ok(detail) => Some(detail),
            Err(error) if error.is_product_not_found() => None,
            Err(error) => return Err(async_graphql::Error::new(error.message)),
        };

        match detail {
            Some(detail) => {
                let mut detail = GqlPricingProductDetail::from(detail);
                if let Some(context) = resolution_context.as_ref() {
                    attach_effective_prices(
                        pricing_read_port.as_ref(),
                        pricing_admin_product_port_context(
                            tenant_id,
                            ctx.data_opt::<AuthContext>(),
                            request_context,
                            requested_locale.as_str(),
                            Some(context),
                            detail.id,
                        ),
                        &mut detail,
                        context,
                    )
                    .await?;
                }
                Ok(Some(detail))
            }
            None => Ok(None),
        }
    }

    async fn storefront_pricing_channels(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<GqlPricingChannelOption>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let tenant = ctx.data::<TenantContext>()?;
        let request = ctx.data_opt::<RequestContext>();
        if tenant_id.is_some_and(|id| id != tenant.id)
            || request.is_some_and(|request| request.tenant_id != tenant.id)
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Storefront catalog reads must use the current tenant",
            ));
        }
        super::require_pricing_storefront_channel_enabled(ctx).await?;

        let map_error = super::query_error_boundary::pricing_channel_options_port_error;
        let provider = ctx
            .data_opt::<GraphqlRuntimeInputs>()
            .and_then(|inputs| {
                inputs.shared_get::<std::sync::Arc<dyn ChannelPublicOptionsReadPort>>()
            })
            .ok_or_else(|| map_error(rustok_api::PortErrorKind::Unavailable))?;
        let correlation_id = request
            .map(|request| request.correlation_id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let deadline = std::time::Duration::from_secs(2);
        let context = rustok_api::PortContext::new(
            tenant.id.to_string(),
            rustok_api::PortActor::service(MODULE_SLUG),
            request.map_or(tenant.default_locale.as_str(), |request| {
                request.locale.as_str()
            }),
            correlation_id,
        )
        .with_claim(CHANNEL_PUBLIC_OPTIONS_READ_CLAIM)
        .with_deadline(deadline);
        let channels =
            tokio::time::timeout(deadline, provider.list_active_channel_options(context))
                .await
                .map_err(|_| map_error(rustok_api::PortErrorKind::Timeout))?
                .map_err(|error| map_error(error.kind))?;

        Ok(channels.into_iter().map(Into::into).collect())
    }

    async fn storefront_active_price_lists(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
    ) -> Result<Vec<GqlActivePriceListOption>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_pricing_storefront_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        if tenant_id.is_some_and(|requested_tenant_id| requested_tenant_id != tenant.id) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Storefront catalog reads must use the current tenant",
            ));
        }
        let tenant_id = tenant.id;
        let request_context = ctx.data_opt::<RequestContext>();
        let explicit_channel = channel_id.is_some() || channel_slug.is_some();
        let selected_channel_id = if explicit_channel {
            channel_id
        } else {
            request_context.and_then(|item| item.channel_id)
        };
        let selected_channel_slug = if explicit_channel {
            normalize_pricing_channel_slug(channel_slug.as_deref())
        } else {
            request_context.and_then(public_channel_slug_from_request)
        };
        let pricing_read_port = selected_pricing_query_port(ctx)?;
        let items = pricing_read_port
            .list_active_price_list_projections(
                pricing_active_lists_port_context(
                    tenant_id,
                    request_context,
                    tenant.default_locale.as_str(),
                    selected_channel_slug.as_deref(),
                ),
                ActivePriceListProjectionRequest {
                    channel_id: selected_channel_id,
                    channel_slug: selected_channel_slug,
                    fallback_locale: Some(tenant.default_locale.clone()),
                },
            )
            .await
            .map_err(|error| async_graphql::Error::new(error.message))?;

        Ok(items.into_iter().map(Into::into).collect())
    }

    /// Product visibility and real base-price coverage from the Pricing owner. Inspection
    /// counts are not currency/quantity-specific selling quotes.
    async fn storefront_pricing_catalog(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
        page: Option<u64>,
        per_page: Option<u64>,
    ) -> Result<GqlStorefrontPricingCatalog> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_pricing_storefront_channel_enabled(ctx).await?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = storefront_catalog_locale(ctx, locale.as_deref(), tenant);
        let request_context = ctx.data_opt::<RequestContext>();
        let explicit_scope = channel_id.is_some() || channel_slug.is_some();
        let selected_id = if explicit_scope {
            channel_id
        } else {
            request_context.and_then(|item| item.channel_id)
        };
        let selected_slug = if explicit_scope {
            normalize_pricing_channel_slug(channel_slug.as_deref())
        } else {
            request_public_channel_slug(ctx)
        };
        let context = pricing_storefront_product_port_context(
            tenant.id,
            &locale,
            selected_slug.as_deref(),
            request_context,
        );
        selected_pricing_query_port(ctx)?
            .list_storefront_product_pricing(
                context,
                StorefrontProductPricingListRequest {
                    fallback_locale: Some(tenant.default_locale.clone()),
                    channel_id: selected_id,
                    channel_slug: selected_slug,
                    page: page.unwrap_or(1),
                    per_page: per_page.unwrap_or(8),
                },
            )
            .await
            .map(Into::into)
            .map_err(|error| async_graphql::Error::new(error.message))
    }

    /// Pricing-authoritative published product detail for storefront consumers.
    ///
    /// Use this root when the caller needs effective prices for an explicit
    /// currency/region/price-list/channel/quantity context.
    #[allow(clippy::too_many_arguments)]
    async fn storefront_pricing_product(
        &self,
        ctx: &Context<'_>,
        handle: Option<String>,
        id: Option<Uuid>,
        locale: Option<String>,
        currency_code: Option<String>,
        region_id: Option<Uuid>,
        price_list_id: Option<Uuid>,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
        quantity: Option<i32>,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlPricingProductDetail>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_pricing_storefront_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        if tenant_id.is_some_and(|requested_tenant_id| requested_tenant_id != tenant.id) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Storefront catalog reads must use the current tenant",
            ));
        }
        let tenant_id = tenant.id;
        let request_context = ctx.data_opt::<RequestContext>();
        let requested_locale = storefront_catalog_locale(ctx, locale.as_deref(), tenant);
        let explicit_channel = channel_id.is_some() || channel_slug.is_some();
        let selected_channel_id = if explicit_channel {
            channel_id
        } else {
            request_context.and_then(|item| item.channel_id)
        };
        let selected_channel_slug = if explicit_channel {
            normalize_pricing_channel_slug(channel_slug.as_deref())
        } else {
            request_public_channel_slug(ctx)
        };
        use rustok_product_ports::StorefrontProductProjectionSubject;
        let subject = match (id, handle.as_deref().map(str::trim)) {
            (Some(product_id), None) if !product_id.is_nil() => {
                StorefrontProductProjectionSubject::ProductId { product_id }
            }
            (None, Some(handle)) if !handle.is_empty() && handle.len() <= 255 => {
                StorefrontProductProjectionSubject::Handle {
                    handle: handle.to_owned(),
                }
            }
            _ => {
                return Err(BoundaryError::new(
                    "Exactly one valid Product id or handle is required",
                ));
            }
        };
        let resolution_context = build_pricing_resolution_context(
            currency_code,
            region_id,
            price_list_id,
            selected_channel_id,
            selected_channel_slug.clone(),
            quantity,
        )?;
        let pricing_read_port = selected_pricing_query_port(ctx)?;
        let detail = pricing_read_port
            .read_storefront_product_pricing_projection(
                pricing_storefront_product_port_context(
                    tenant_id,
                    requested_locale.as_str(),
                    selected_channel_slug.as_deref(),
                    request_context,
                ),
                StorefrontProductPricingProjectionRequest {
                    public_channel_id: selected_channel_id,
                    subject,
                    fallback_locale: Some(tenant.default_locale.clone()),
                    public_channel_slug: selected_channel_slug.clone(),
                },
            )
            .await
            .map_err(|error| async_graphql::Error::new(error.message))?;

        match detail {
            Some(detail) => {
                let mut detail = GqlPricingProductDetail::from(detail);
                if let Some(context) = resolution_context.as_ref() {
                    attach_effective_prices(
                        pricing_read_port.as_ref(),
                        pricing_storefront_product_port_context(
                            tenant_id,
                            requested_locale.as_str(),
                            context.channel_slug.as_deref(),
                            request_context,
                        ),
                        &mut detail,
                        context,
                    )
                    .await?;
                }
                Ok(Some(detail))
            }
            None => Ok(None),
        }
    }

    async fn storefront_regions(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        locale: Option<String>,
    ) -> Result<Vec<GqlRegion>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_storefront_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = current_tenant_scope(ctx, tenant_id, "storefront_regions")?;
        let requested_locale =
            resolve_commerce_graphql_locale(ctx, locale.as_deref(), tenant.default_locale.as_str());
        let regions = async {
            let port = crate::graphql_runtime::selected_region_read_port(ctx).ok_or_else(|| {
                rustok_api::PortError::unavailable(
                    "commerce.storefront_region_provider_missing",
                    "Storefront Region provider is unavailable",
                )
            })?;
            let regions = crate::services::context::bounded_region_read(
                port.list_regions_for_tenant(
                    rustok_api::PortContext::new(
                        tenant_id.to_string(),
                        rustok_api::PortActor::service("commerce.graphql-regions"),
                        requested_locale.as_str(),
                        format!("graphql-regions:{tenant_id}"),
                    )
                    .with_deadline(std::time::Duration::from_secs(3)),
                    RegionListRequest {
                        requested_locale: Some(requested_locale),
                        tenant_default_locale: Some(tenant.default_locale.clone()),
                    },
                ),
            )
            .await?;
            if regions
                .iter()
                .any(|item| item.region.tenant_id != tenant_id || item.region.id.is_nil())
            {
                return Err(rustok_api::PortError::invariant_violation(
                    "commerce.storefront_region_invalid_projection",
                    "Region provider returned an invalid projection",
                ));
            }
            Ok(regions)
        }
        .await
        .map_err(|error| {
            // Compatibility format: the source boundary intercepts this exact shape and
            // forwards the typed owner error to the region boundary message.
            async_graphql::Error::new(format!("{}: {}", error.code, error.message))
        })?;

        Ok(regions
            .into_iter()
            .map(|projection| projection.region.into())
            .collect())
    }

    async fn storefront_shipping_options(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        filter: Option<StorefrontContextFilter>,
    ) -> Result<Vec<GqlShippingOption>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_storefront_channel_enabled(ctx).await?;

        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        if let Some(auth) = ctx.data_opt::<AuthContext>()
            && auth.tenant_id != tenant.id
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Authenticated actor is not bound to the current tenant",
            ));
        }
        if tenant_id.is_some_and(|requested_tenant_id| requested_tenant_id != tenant.id) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Storefront shipping-option reads must use the current tenant",
            ));
        }
        let tenant_id = tenant.id;
        let customer_id =
            resolve_optional_storefront_customer_id(ctx, tenant_id, ctx.data_opt::<AuthContext>())
                .await?;
        let filter = filter.unwrap_or(StorefrontContextFilter {
            cart_id: None,
            region_id: None,
            country_code: None,
            locale: None,
            currency_code: None,
        });
        let (context, public_channel_slug, required_shipping_profiles) =
            if let Some(cart_id) = filter.cart_id {
                let cart_port = contextual_cart_storefront_port(
                    crate::graphql_runtime::selected_cart_storefront_port(ctx)?,
                );
                let cart = cart_port
                    .read_storefront_cart(
                        graphql_cart_port_context(tenant_id, cart_id),
                        CartStorefrontReadRequest { cart_id },
                    )
                    .await
                    .map_err(|error| async_graphql::Error::new(error.message))?;
                ensure_storefront_cart_access(&cart, customer_id)?;
                let saved_channel = resolve_cart_shipping_channel(ctx, tenant_id, &cart).await?;
                let required_shipping_profiles =
                    load_cart_shipping_profile_slugs(db, tenant_id, &cart).await?;
                (
                    StoreContextService::with_selected_ports(
                        crate::graphql_runtime::selected_channel_locales(ctx),
                        crate::graphql_runtime::selected_region_read_port(ctx),
                    )
                    .resolve_cart_context(tenant_id, &cart)
                    .await
                    .map_err(map_storefront_query_context_error)?,
                    saved_channel,
                    required_shipping_profiles,
                )
            } else {
                (
                    resolve_storefront_context(
                        ctx,
                        tenant_id,
                        filter.region_id,
                        filter.country_code,
                        filter.locale,
                        filter.currency_code,
                    )
                    .await?,
                    request_public_channel_slug(ctx),
                    Default::default(),
                )
            };

        let actor = ctx
            .data_opt::<AuthContext>()
            .map(|auth| rustok_api::PortActor::user(auth.user_id.to_string()))
            .unwrap_or_else(|| rustok_api::PortActor::service("commerce-storefront-graphql"));
        let owner_context = shipping_option_graphql_read_port_context(
            tenant_id,
            "storefront_shipping_options",
            context.locale.as_str(),
            public_channel_slug.as_deref(),
            None,
            actor,
        );
        let shipping_option_read_runtime =
            crate::graphql_runtime::shipping_option_read_runtime_from_context(ctx);
        let mut options = shipping_option_read_runtime
            .shipping_option_read_port()
            .list_shipping_option_projections(
                owner_context.clone(),
                ListShippingOptionProjectionsRequest {
                    requested_locale: Some(context.locale.clone()),
                    tenant_default_locale: Some(context.default_locale.clone()),
                },
            )
            .await
            .map_err(|error| {
                super::query_error_boundary::shipping_option_port_error(&owner_context, error)
            })?;

        if let Some(currency_code) = context.currency_code.as_deref() {
            options.retain(|option| option.currency_code.eq_ignore_ascii_case(currency_code));
        }
        options.retain(|option| {
            is_metadata_visible_for_public_channel(&option.metadata, public_channel_slug.as_deref())
                && is_shipping_option_compatible_with_profiles(option, &required_shipping_profiles)
        });

        Ok(options.into_iter().map(Into::into).collect())
    }

    async fn storefront_me(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlCustomer> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_storefront_channel_enabled(ctx).await?;

        let _tenant = ctx.data::<TenantContext>()?;
        let tenant_id = current_tenant_scope(ctx, tenant_id, "storefront_me")?;
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let customer = read_customer_projection_by_user(ctx, tenant_id, auth)
            .await
            .map_err(|error| match error.code.as_str() {
                "customer.customer_by_user_not_found" => {
                    <FieldError as GraphQLError>::unauthenticated()
                }
                _ => async_graphql::Error::new(error.message),
            })?;

        Ok(customer.into())
    }

    async fn storefront_returns(
        &self,
        ctx: &Context<'_>,
        order_id: Uuid,
        tenant_id: Option<Uuid>,
        filter: Option<StorefrontReturnsFilter>,
    ) -> Result<GqlOrderReturnList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_storefront_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = current_tenant_scope(ctx, tenant_id, "storefront_returns")?;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());

        let filter = filter.unwrap_or(StorefrontReturnsFilter {
            status: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);

        let Some(_order) =
            load_storefront_customer_order(tenant, ctx, tenant_id, order_id, locale.as_str())
                .await?
        else {
            return Ok(GqlOrderReturnList {
                items: Vec::new(),
                total: 0,
                page,
                per_page,
                has_next: false,
            });
        };

        const OPERATION: &str = "list_order_return_projections";
        let context = order_query_context(ctx, tenant_id, None, OPERATION, tenant_id);
        let request = ListOrderReturnProjectionsRequest {
            page,
            per_page,
            order_id: Some(order_id),
            status: filter.status,
        };
        let result = order_query_read_port(ctx)
            .list_order_return_projections(context.clone(), request.clone())
            .await
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        validate_order_return_projection_page(tenant_id, &request, &result)
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        let total = result.total;
        let items = result.items;

        Ok(GqlOrderReturnList {
            items: items.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next: page.saturating_mul(per_page) < total,
        })
    }

    async fn storefront_refunds(
        &self,
        ctx: &Context<'_>,
        order_id: Uuid,
        tenant_id: Option<Uuid>,
        filter: Option<StorefrontRefundsFilter>,
    ) -> Result<GqlRefundList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_storefront_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = current_tenant_scope(ctx, tenant_id, "storefront_refunds")?;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());

        let filter = filter.unwrap_or(StorefrontRefundsFilter {
            status: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);

        let Some(_order) =
            load_storefront_customer_order(tenant, ctx, tenant_id, order_id, locale.as_str())
                .await?
        else {
            return Ok(GqlRefundList {
                items: Vec::new(),
                total: 0,
                page,
                per_page,
                has_next: false,
            });
        };

        const OPERATION: &str = "list_refunds_by_order";
        let context = payment_query_context(ctx, tenant_id, OPERATION, order_id);
        let request = ListRefundsByOrderRequest {
            page,
            per_page,
            order_id,
            status: filter.status,
        };
        let result = crate::graphql_runtime::payment_read_runtime_from_context(ctx)
            .order_read_port()
            .list_refunds_by_order(context.clone(), request.clone())
            .await
            .map_err(|error| payment_query_port_error(&context, OPERATION, error))?;
        validate_payment_order_refund_page(tenant_id, &request, &result)
            .map_err(|error| payment_query_port_error(&context, OPERATION, error))?;
        let (items, total) = (result.items, result.total);

        Ok(GqlRefundList {
            items: items.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next: page.saturating_mul(per_page) < total,
        })
    }

    async fn storefront_order_changes(
        &self,
        ctx: &Context<'_>,
        order_id: Uuid,
        tenant_id: Option<Uuid>,
        filter: Option<StorefrontOrderChangesFilter>,
    ) -> Result<GqlOrderChangeList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_storefront_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = current_tenant_scope(ctx, tenant_id, "storefront_order_changes")?;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());

        let filter = filter.unwrap_or(StorefrontOrderChangesFilter {
            status: None,
            change_type: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);

        let Some(_order) =
            load_storefront_customer_order(tenant, ctx, tenant_id, order_id, locale.as_str())
                .await?
        else {
            return Ok(GqlOrderChangeList {
                items: Vec::new(),
                total: 0,
                page,
                per_page,
                has_next: false,
            });
        };

        const OPERATION: &str = "list_order_change_projections";
        let context = order_query_context(ctx, tenant_id, None, OPERATION, tenant_id);
        let request = ListOrderChangeProjectionsRequest {
            page,
            per_page,
            order_id: Some(order_id),
            status: filter.status,
            change_type: filter.change_type,
        };
        let result = order_query_read_port(ctx)
            .list_order_change_projections(context.clone(), request.clone())
            .await
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        validate_order_change_projection_page(tenant_id, &request, &result)
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        let total = result.total;
        let items = result.items;

        Ok(GqlOrderChangeList {
            items: items.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next: page.saturating_mul(per_page) < total,
        })
    }

    async fn storefront_order(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlOrder>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_storefront_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = current_tenant_scope(ctx, tenant_id, "storefront_order")?;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());

        let order =
            load_storefront_customer_order(tenant, ctx, tenant_id, id, locale.as_str()).await?;

        Ok(order.map(Into::into))
    }

    async fn storefront_orders(
        &self,
        ctx: &Context<'_>,
        page: Option<u64>,
        per_page: Option<u64>,
        status: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlOrderList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_storefront_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = current_tenant_scope(ctx, tenant_id, "storefront_orders")?;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());

        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let customer_id = resolve_optional_storefront_customer_id(ctx, tenant_id, Some(auth))
            .await?
            .ok_or_else(<FieldError as GraphQLError>::unauthenticated)?;

        let page = page.unwrap_or(1).max(1);
        let per_page = per_page.unwrap_or(20).clamp(1, 100);

        const OPERATION: &str = "list_order_projections";
        let context =
            order_query_context(ctx, tenant_id, Some(locale.as_str()), OPERATION, tenant_id);
        let request = ListOrderProjectionsRequest {
            page,
            per_page,
            status,
            customer_id: Some(customer_id),
            tenant_default_locale: Some(tenant.default_locale.clone()),
        };
        let result = order_query_read_port(ctx)
            .list_order_projections(context.clone(), request.clone())
            .await
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        validate_order_projection_page(tenant_id, &request, &result)
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        let total = result.total;
        let orders = result.items;

        Ok(GqlOrderList {
            items: orders.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next: page.saturating_mul(per_page) < total,
        })
    }

    async fn storefront_cart(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlCart>> {
        super::require_storefront_cart_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = current_tenant_scope(ctx, tenant_id, "Storefront cart reads")?;
        let customer_id =
            resolve_optional_storefront_customer_id(ctx, tenant_id, ctx.data_opt::<AuthContext>())
                .await?;
        let cart_port = contextual_cart_storefront_port(
            crate::graphql_runtime::selected_cart_storefront_port(ctx)?,
        );
        let cart = match cart_port
            .read_storefront_cart(
                graphql_cart_port_context(tenant_id, id),
                CartStorefrontReadRequest { cart_id: id },
            )
            .await
        {
            Ok(cart) => cart,
            Err(error) if error.code == "cart.cart_not_found" => return Ok(None),
            Err(error) => return Err(error.message.into()),
        };

        ensure_storefront_cart_access(&cart, customer_id)?;
        if cart.delivery_groups.is_empty() {
            return Ok(Some(cart.into()));
        }
        let request_context = ctx.data::<RequestContext>()?;
        let channel = resolve_cart_shipping_channel(ctx, tenant_id, &cart).await?;
        let actor = ctx
            .data_opt::<AuthContext>()
            .map(|auth| rustok_api::PortActor::user(auth.user_id.to_string()))
            .unwrap_or_else(|| rustok_api::PortActor::service("commerce-storefront-graphql"));
        let owner_context = shipping_option_graphql_read_port_context(
            tenant_id,
            "storefront_cart",
            request_context.locale.as_str(),
            channel.as_deref(),
            Some(cart.id),
            actor,
        );
        let shipping_option_read_runtime =
            crate::graphql_runtime::shipping_option_read_runtime_from_context(ctx);
        let options = shipping_option_read_runtime
            .shipping_option_read_port()
            .list_shipping_option_projections(
                owner_context.clone(),
                ListShippingOptionProjectionsRequest {
                    requested_locale: Some(request_context.locale.clone()),
                    tenant_default_locale: Some(tenant.default_locale.clone()),
                },
            )
            .await
            .map_err(|error| {
                super::query_error_boundary::shipping_option_port_error(&owner_context, error)
            })?;
        let cart = enrich_cart_delivery_groups_from_options(cart, options, channel.as_deref());
        Ok(Some(cart.into()))
    }

    async fn storefront_payment_collection(
        &self,
        ctx: &Context<'_>,
        cart_id: Uuid,
    ) -> Result<Option<GqlPaymentCollection>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_storefront_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        let customer_id =
            resolve_optional_storefront_customer_id(ctx, tenant.id, ctx.data_opt::<AuthContext>())
                .await?;
        let cart_port = contextual_cart_storefront_port(
            crate::graphql_runtime::selected_cart_storefront_port(ctx)?,
        );
        let cart = match cart_port
            .read_storefront_cart(
                graphql_cart_port_context(tenant.id, cart_id),
                CartStorefrontReadRequest { cart_id },
            )
            .await
        {
            Ok(cart) => cart,
            Err(error) if error.code == "cart.cart_not_found" => return Ok(None),
            Err(error) => return Err(error.message.into()),
        };
        ensure_storefront_cart_access(&cart, customer_id)?;

        const OPERATION: &str = "find_reusable_collection_by_cart";
        let context = payment_query_context(ctx, tenant.id, OPERATION, cart.id);
        let request = ReusablePaymentCollectionByCartRequest { cart_id: cart.id };
        let collection = crate::graphql_runtime::payment_read_runtime_from_context(ctx)
            .cart_read_port()
            .find_reusable_collection_by_cart(context.clone(), request.clone())
            .await
            .map_err(|error| payment_query_port_error(&context, OPERATION, error))?;
        crate::storefront_checkout_runtime::validate_storefront_reusable_payment_collection(
            tenant.id,
            cart.id,
            cart.customer_id,
            &collection,
        )
        .map_err(|error| payment_query_port_error(&context, OPERATION, error))?;
        Ok(collection.map(Into::into))
    }

    async fn order(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<GqlAdminOrderDetail>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::ORDERS_READ],
            "Permission denied: orders:read required",
        )?;

        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Order detail reads")?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());

        const OPERATION: &str = "read_order_projection";
        let context = order_query_context(ctx, tenant_id, Some(locale.as_str()), OPERATION, id);
        let request = ReadOrderProjectionRequest {
            order_id: id,
            tenant_default_locale: Some(tenant.default_locale.clone()),
        };
        let order = match order_query_read_port(ctx)
            .read_order_projection(context.clone(), request.clone())
            .await
        {
            Ok(order) => {
                validate_order_projection_response(tenant_id, &request, &order)
                    .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
                order
            }
            Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(order_query_port_error(&context, OPERATION, error)),
        };
        const PAYMENT_OPERATION: &str = "find_latest_collection_by_order";
        let payment_context = payment_query_context(ctx, tenant_id, PAYMENT_OPERATION, id);
        let payment_request = LatestPaymentCollectionByOrderRequest { order_id: id };
        let payment_collection = crate::graphql_runtime::payment_read_runtime_from_context(ctx)
            .order_read_port()
            .find_latest_collection_by_order(payment_context.clone(), payment_request.clone())
            .await
            .map_err(|error| {
                payment_query_port_error(&payment_context, PAYMENT_OPERATION, error)
            })?;
        validate_latest_payment_collection_response(
            tenant_id,
            &payment_request,
            &payment_collection,
        )
        .map_err(|error| payment_query_port_error(&payment_context, PAYMENT_OPERATION, error))?;
        let fulfillment_tenant_id =
            current_tenant_scope(ctx, Some(tenant_id), "Order fulfillment reads")?;
        let fulfillment = FulfillmentService::new(ctx)
            .find_by_order(fulfillment_tenant_id, id)
            .await
            .map_err(|err| async_graphql::Error::new(err.to_string()))?;

        Ok(Some(GqlAdminOrderDetail {
            order: order.into(),
            payment_collection: payment_collection.map(Into::into),
            fulfillment: fulfillment.map(Into::into),
        }))
    }

    async fn orders(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        filter: Option<OrdersFilter>,
    ) -> Result<GqlOrderList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::ORDERS_LIST],
            "Permission denied: orders:list required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Order list reads")?;

        let tenant = ctx.data::<TenantContext>()?;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());
        let filter = filter.unwrap_or(OrdersFilter {
            status: None,
            customer_id: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);
        const OPERATION: &str = "list_order_projections";
        let context =
            order_query_context(ctx, tenant_id, Some(locale.as_str()), OPERATION, tenant_id);
        let request = ListOrderProjectionsRequest {
            page,
            per_page,
            status: filter.status,
            customer_id: filter.customer_id,
            tenant_default_locale: Some(tenant.default_locale.clone()),
        };
        let result = order_query_read_port(ctx)
            .list_order_projections(context.clone(), request.clone())
            .await
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        validate_order_projection_page(tenant_id, &request, &result)
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        let total = result.total;
        let orders = result.items;

        Ok(GqlOrderList {
            items: orders.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next: page.saturating_mul(per_page) < total,
        })
    }

    async fn order_change(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<GqlOrderChange>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::ORDERS_READ],
            "Permission denied: orders:read required",
        )?;

        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Order change reads")?;
        const OPERATION: &str = "read_order_change_projection";
        let context = order_query_context(ctx, tenant_id, None, OPERATION, id);
        let request = ReadOrderChangeProjectionRequest { change_id: id };
        let item = match order_query_read_port(ctx)
            .read_order_change_projection(context.clone(), request.clone())
            .await
        {
            Ok(item) => {
                validate_order_change_projection_response(tenant_id, &request, &item)
                    .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
                item
            }
            Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(order_query_port_error(&context, OPERATION, error)),
        };

        Ok(Some(item.into()))
    }

    async fn order_changes(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        filter: Option<OrderChangesFilter>,
    ) -> Result<GqlOrderChangeList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::ORDERS_READ],
            "Permission denied: orders:read required",
        )?;

        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Order change list reads")?;
        let filter = filter.unwrap_or(OrderChangesFilter {
            order_id: None,
            status: None,
            change_type: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);
        const OPERATION: &str = "list_order_change_projections";
        let context = order_query_context(ctx, tenant_id, None, OPERATION, tenant_id);
        let request = ListOrderChangeProjectionsRequest {
            page,
            per_page,
            order_id: filter.order_id,
            status: filter.status,
            change_type: filter.change_type,
        };
        let result = order_query_read_port(ctx)
            .list_order_change_projections(context.clone(), request.clone())
            .await
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        validate_order_change_projection_page(tenant_id, &request, &result)
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        let total = result.total;
        let items = result.items;

        Ok(GqlOrderChangeList {
            items: items.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next: page.saturating_mul(per_page) < total,
        })
    }

    async fn order_return(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<GqlOrderReturn>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::ORDERS_READ],
            "Permission denied: orders:read required",
        )?;

        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Order return reads")?;
        const OPERATION: &str = "read_order_return_projection";
        let context = order_query_context(ctx, tenant_id, None, OPERATION, id);
        let request = ReadOrderReturnProjectionRequest { return_id: id };
        let item = match order_query_read_port(ctx)
            .read_order_return_projection(context.clone(), request.clone())
            .await
        {
            Ok(item) => {
                validate_order_return_projection_response(tenant_id, &request, &item)
                    .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
                item
            }
            Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(order_query_port_error(&context, OPERATION, error)),
        };

        Ok(Some(item.into()))
    }

    async fn order_returns(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        filter: Option<OrderReturnsFilter>,
    ) -> Result<GqlOrderReturnList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::ORDERS_READ],
            "Permission denied: orders:read required",
        )?;

        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Order return list reads")?;
        let filter = filter.unwrap_or(OrderReturnsFilter {
            order_id: None,
            status: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);
        const OPERATION: &str = "list_order_return_projections";
        let context = order_query_context(ctx, tenant_id, None, OPERATION, tenant_id);
        let request = ListOrderReturnProjectionsRequest {
            page,
            per_page,
            order_id: filter.order_id,
            status: filter.status,
        };
        let result = order_query_read_port(ctx)
            .list_order_return_projections(context.clone(), request.clone())
            .await
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        validate_order_return_projection_page(tenant_id, &request, &result)
            .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
        let total = result.total;
        let items = result.items;

        Ok(GqlOrderReturnList {
            items: items.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next: page.saturating_mul(per_page) < total,
        })
    }

    async fn payment_collection(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<GqlPaymentCollection>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PAYMENTS_READ],
            "Permission denied: payments:read required",
        )?;

        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Payment collection reads")?;
        const OPERATION: &str = "read_payment_collection_projection";
        let context = payment_query_context(ctx, tenant_id, OPERATION, id);
        let request = ReadPaymentCollectionProjectionRequest { collection_id: id };
        let collection = match crate::graphql_runtime::payment_read_runtime_from_context(ctx)
            .admin_read_port()
            .read_payment_collection_projection(context.clone(), request.clone())
            .await
        {
            Ok(value) => {
                validate_payment_collection_projection_response(tenant_id, &request, &value)
                    .map_err(|error| payment_query_port_error(&context, OPERATION, error))?;
                value
            }
            Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(payment_query_port_error(&context, OPERATION, error)),
        };

        Ok(Some(collection.into()))
    }

    async fn payment_collections(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        filter: Option<PaymentCollectionsFilter>,
    ) -> Result<GqlPaymentCollectionList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PAYMENTS_READ],
            "Permission denied: payments:read required",
        )?;

        let tenant_id =
            current_tenant_scope(ctx, Some(tenant_id), "Payment collection list reads")?;
        let filter = filter.unwrap_or(PaymentCollectionsFilter {
            status: None,
            order_id: None,
            cart_id: None,
            customer_id: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);
        const OPERATION: &str = "list_payment_collection_projections";
        let context = payment_query_context(ctx, tenant_id, OPERATION, tenant_id);
        let request = ListPaymentCollectionProjectionsRequest {
            page,
            per_page,
            status: filter.status,
            order_id: filter.order_id,
            cart_id: filter.cart_id,
            customer_id: filter.customer_id,
        };
        let result = crate::graphql_runtime::payment_read_runtime_from_context(ctx)
            .admin_read_port()
            .list_payment_collection_projections(context.clone(), request.clone())
            .await
            .map_err(|error| payment_query_port_error(&context, OPERATION, error))?;
        validate_payment_collection_projection_page(tenant_id, &request, &result)
            .map_err(|error| payment_query_port_error(&context, OPERATION, error))?;
        let (items, total) = (result.items, result.total);

        Ok(GqlPaymentCollectionList {
            items: items.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next: page.saturating_mul(per_page) < total,
        })
    }

    async fn refund(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<GqlRefund>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PAYMENTS_READ],
            "Permission denied: payments:read required",
        )?;

        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Refund reads")?;
        const OPERATION: &str = "read_refund_projection";
        let context = payment_query_context(ctx, tenant_id, OPERATION, id);
        let request = ReadRefundProjectionRequest { refund_id: id };
        let refund = match crate::graphql_runtime::payment_read_runtime_from_context(ctx)
            .admin_read_port()
            .read_refund_projection(context.clone(), request.clone())
            .await
        {
            Ok(value) => {
                validate_refund_projection_response(tenant_id, &request, &value)
                    .map_err(|error| payment_query_port_error(&context, OPERATION, error))?;
                value
            }
            Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(payment_query_port_error(&context, OPERATION, error)),
        };

        Ok(Some(refund.into()))
    }

    async fn refunds(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        filter: Option<RefundsFilter>,
    ) -> Result<GqlRefundList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PAYMENTS_READ],
            "Permission denied: payments:read required",
        )?;

        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Refund list reads")?;
        let filter = filter.unwrap_or(RefundsFilter {
            payment_collection_id: None,
            order_id: None,
            status: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);
        const OPERATION: &str = "list_refund_projections";
        let context = payment_query_context(ctx, tenant_id, OPERATION, tenant_id);
        let request = ListRefundProjectionsRequest {
            page,
            per_page,
            payment_collection_id: filter.payment_collection_id,
            order_id: filter.order_id,
            status: filter.status,
        };
        let result = crate::graphql_runtime::payment_read_runtime_from_context(ctx)
            .admin_read_port()
            .list_refund_projections(context.clone(), request.clone())
            .await
            .map_err(|error| payment_query_port_error(&context, OPERATION, error))?;
        validate_refund_projection_page(tenant_id, &request, &result)
            .map_err(|error| payment_query_port_error(&context, OPERATION, error))?;
        let (items, total) = (result.items, result.total);

        Ok(GqlRefundList {
            items: items.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next: page.saturating_mul(per_page) < total,
        })
    }

    async fn shipping_option(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<GqlShippingOption>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_READ],
            "Permission denied: fulfillments:read required",
        )?;

        let tenant = ctx.data::<TenantContext>()?;
        if tenant_id != tenant.id {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Shipping-option reads must use the current tenant",
            ));
        }
        let tenant_id = tenant.id;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());
        let owner_context = shipping_option_graphql_read_port_context(
            tenant_id,
            "shipping_option",
            locale.as_str(),
            ctx.data_opt::<RequestContext>()
                .and_then(|request| request.channel_slug.as_deref()),
            Some(id),
            rustok_api::PortActor::user(auth.user_id.to_string()),
        );
        let shipping_option_read_runtime =
            crate::graphql_runtime::shipping_option_read_runtime_from_context(ctx);
        match shipping_option_read_runtime
            .shipping_option_read_port()
            .read_shipping_option_projection(
                owner_context.clone(),
                ReadShippingOptionProjectionRequest {
                    shipping_option_id: id,
                    requested_locale: Some(locale),
                    tenant_default_locale: Some(tenant.default_locale.clone()),
                },
            )
            .await
        {
            Ok(option) => Ok(Some(option.into())),
            Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => Ok(None),
            Err(error) => Err(super::query_error_boundary::shipping_option_port_error(
                &owner_context,
                error,
            )),
        }
    }

    async fn shipping_options(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        filter: Option<ShippingOptionsFilter>,
    ) -> Result<GqlShippingOptionList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_READ],
            "Permission denied: fulfillments:read required",
        )?;

        let tenant = ctx.data::<TenantContext>()?;
        if tenant_id != tenant.id {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Shipping-option reads must use the current tenant",
            ));
        }
        let tenant_id = tenant.id;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());
        let filter = filter.unwrap_or(ShippingOptionsFilter {
            active: None,
            currency_code: None,
            provider_id: None,
            search: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);
        let owner_context = shipping_option_graphql_read_port_context(
            tenant_id,
            "shipping_options",
            locale.as_str(),
            ctx.data_opt::<RequestContext>()
                .and_then(|request| request.channel_slug.as_deref()),
            None,
            rustok_api::PortActor::user(auth.user_id.to_string()),
        );
        let shipping_option_read_runtime =
            crate::graphql_runtime::shipping_option_read_runtime_from_context(ctx);
        let mut items = shipping_option_read_runtime
            .shipping_option_admin_read_port()
            .list_all_shipping_option_projections(
                owner_context.clone(),
                ListAllShippingOptionProjectionsRequest {
                    requested_locale: Some(locale),
                    tenant_default_locale: Some(tenant.default_locale.clone()),
                },
            )
            .await
            .map_err(|error| {
                super::query_error_boundary::shipping_option_port_error(&owner_context, error)
            })?;
        if let Some(active) = filter.active {
            items.retain(|option| option.active == active);
        }
        if let Some(currency_code) = filter.currency_code.as_deref() {
            items.retain(|option| option.currency_code.eq_ignore_ascii_case(currency_code));
        }
        if let Some(provider_id) = filter.provider_id.as_deref() {
            items.retain(|option| option.provider_id.eq_ignore_ascii_case(provider_id));
        }
        if let Some(search) = filter.search.as_deref() {
            let search = search.trim().to_ascii_lowercase();
            if !search.is_empty() {
                items.retain(|option| option.name.to_ascii_lowercase().contains(&search));
            }
        }
        let total = items.len() as u64;
        let offset = (page - 1).saturating_mul(per_page);
        let paged = items
            .into_iter()
            .skip(usize::try_from(offset).unwrap_or(usize::MAX))
            .take(per_page as usize)
            .map(Into::into)
            .collect();

        Ok(GqlShippingOptionList {
            items: paged,
            total,
            page,
            per_page,
            has_next: page < total.div_ceil(per_page),
        })
    }

    async fn shipping_profiles(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        filter: Option<ShippingProfilesFilter>,
    ) -> Result<GqlShippingProfileList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_READ],
            "Permission denied: fulfillments:read required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Shipping profile reads")?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());

        let filter = filter.unwrap_or(ShippingProfilesFilter {
            active: None,
            search: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);

        let (items, total) = ShippingProfileService::new(db.clone())
            .list_shipping_profiles(
                tenant_id,
                crate::dto::ListShippingProfilesInput {
                    active: filter.active,
                    search: filter.search,
                    page,
                    per_page,
                    locale: Some(locale.clone()),
                },
                Some(locale.as_str()),
                Some(tenant.default_locale.as_str()),
            )
            .await?;

        let has_next = (page * per_page) < total;
        Ok(GqlShippingProfileList {
            items: items.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next,
        })
    }

    async fn shipping_profile(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<GqlShippingProfile>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_READ],
            "Permission denied: fulfillments:read required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Shipping profile reads")?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = resolve_commerce_graphql_locale(ctx, None, tenant.default_locale.as_str());

        match ShippingProfileService::new(db.clone())
            .get_shipping_profile(
                tenant_id,
                id,
                Some(locale.as_str()),
                Some(tenant.default_locale.as_str()),
            )
            .await
        {
            Ok(profile) => Ok(Some(profile.into())),
            Err(CommerceError::ShippingProfileNotFound(_)) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    async fn fulfillment(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<GqlFulfillment>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_READ],
            "Permission denied: fulfillments:read required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Fulfillment reads")?;

        let fulfillment = match FulfillmentService::new(ctx)
            .get_fulfillment(tenant_id, id)
            .await
        {
            Ok(fulfillment) => fulfillment,
            Err(rustok_fulfillment::error::FulfillmentError::FulfillmentNotFound(_)) => {
                return Ok(None);
            }
            Err(err) => return Err(async_graphql::Error::new(err.to_string())),
        };

        Ok(Some(fulfillment.into()))
    }

    async fn fulfillments(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        filter: Option<FulfillmentsFilter>,
    ) -> Result<GqlFulfillmentList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_READ],
            "Permission denied: fulfillments:read required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Fulfillment reads")?;

        let filter = filter.unwrap_or(FulfillmentsFilter {
            status: None,
            order_id: None,
            customer_id: None,
            page: Some(1),
            per_page: Some(20),
        });
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);
        let (items, total) = FulfillmentService::new(ctx)
            .list_fulfillments(
                tenant_id,
                rustok_fulfillment_ports::ListFulfillmentProjectionsRequest {
                    page,
                    per_page,
                    status: filter.status,
                    order_id: filter.order_id,
                    customer_id: filter.customer_id,
                },
            )
            .await
            .map_err(|err| async_graphql::Error::new(err.to_string()))?;

        Ok(GqlFulfillmentList {
            items: items.into_iter().map(Into::into).collect(),
            total,
            page,
            per_page,
            has_next: page < total.div_ceil(per_page),
        })
    }

    /// Catalog-authoritative admin product detail.
    ///
    /// Variant `prices` here are compatibility snapshots for catalog/product
    /// consumers; pricing-authoritative reads live under `adminPricingProduct`.
    async fn product(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
        locale: Option<String>,
        include_all_translations: Option<bool>,
    ) -> Result<Option<GqlProduct>> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        super::require_storefront_channel_enabled(ctx).await?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;

        let tenant = ctx.data::<TenantContext>()?;
        let locale =
            resolve_commerce_graphql_locale(ctx, locale.as_deref(), tenant.default_locale.as_str());
        let request_context = ctx.data_opt::<RequestContext>();
        let port_context = rustok_api::PortContext::new(
            tenant_id.to_string(),
            rustok_api::PortActor::user(auth.user_id.to_string()),
            locale.as_str(),
            format!("commerce-graphql-product:legacy-product:{id}"),
        )
        .with_deadline(std::time::Duration::from_secs(2));
        let port_context = match request_context.and_then(|context| context.channel_slug.as_deref())
        {
            Some(channel) => port_context.with_channel(channel),
            None => port_context,
        };
        let product_read_port = crate::graphql_runtime::selected_product_catalog_read_port(ctx)
            .ok_or_else(|| {
                crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    rustok_api::PortError::unavailable(
                        "product.catalog_read_unavailable",
                        "Product read provider is unavailable",
                    ),
                    "legacy_product",
                )
            })?;
        let product = match product_read_port
            .read_product_projection(
                port_context.clone(),
                rustok_product_ports::ProductProjectionRequest {
                    product_id: id,
                    locale: Some(locale.clone()),
                    fallback_locale: Some(tenant.default_locale.clone()),
                },
            )
            .await
        {
            Ok(product) => product,
            Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(FieldError::from(
                    crate::graphql::product_catalog::product_catalog_port_error(
                        &port_context,
                        error,
                        "legacy_product",
                    ),
                ));
            }
        };

        let product = if include_all_translations.unwrap_or(false) {
            product
        } else {
            localized_product_response(product, &locale, tenant.default_locale.as_str())
        };
        Ok(Some(product.into()))
    }

    async fn products(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        locale: Option<String>,
        filter: Option<ProductsFilter>,
    ) -> Result<GqlProductList> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_LIST],
            "Permission denied: products:list required",
        )?;

        let tenant = ctx.data::<TenantContext>()?;
        let locale =
            resolve_commerce_graphql_locale(ctx, locale.as_deref(), tenant.default_locale.as_str());
        let filter = filter.unwrap_or(ProductsFilter {
            status: None,
            vendor: None,
            search: None,
            page: Some(1),
            per_page: Some(20),
        });
        let requested_limit = filter.per_page;
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(20).clamp(1, 100);
        let request_context = ctx.data_opt::<RequestContext>();
        let port_context = rustok_api::PortContext::new(
            tenant_id.to_string(),
            rustok_api::PortActor::user(auth.user_id.to_string()),
            locale.as_str(),
            format!("commerce-graphql-product:legacy-products:{page}:{per_page}"),
        )
        .with_deadline(std::time::Duration::from_secs(2));
        let port_context = match request_context.and_then(|context| context.channel_slug.as_deref())
        {
            Some(channel) => port_context.with_channel(channel),
            None => port_context,
        };
        let product_read_port = crate::graphql_runtime::selected_product_catalog_read_port(ctx)
            .ok_or_else(|| {
                crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    rustok_api::PortError::unavailable(
                        "product.catalog_read_unavailable",
                        "Product read provider is unavailable",
                    ),
                    "legacy_products",
                )
            })?;
        let products = product_read_port
            .list_legacy_admin_products(
                port_context.clone(),
                rustok_product_ports::LegacyAdminProductsRequest {
                    locale: Some(locale),
                    fallback_locale: Some(tenant.default_locale.clone()),
                    search: filter.search,
                    status: filter.status.map(Into::into),
                    vendor: filter.vendor,
                    page,
                    per_page,
                },
            )
            .await
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    error,
                    "legacy_products",
                ))
            })?;
        let has_next = products.has_next;
        let items = products
            .items
            .into_iter()
            .map(|item| GqlProductListItem {
                id: item.id,
                status: item.status.into(),
                title: item.title,
                handle: item.handle,
                seller_id: item.seller_id,
                vendor: item.vendor,
                product_type: item.product_type,
                shipping_profile_slug: Some(
                    item.shipping_profile_slug
                        .as_deref()
                        .and_then(crate::storefront_shipping::normalize_shipping_profile_slug)
                        .unwrap_or_else(|| "default".to_string()),
                ),
                tags: item.tags,
                // Legacy REST-catalog projection: the storefront price/image
                // snapshot belongs to `storefrontProductCatalog`, which carries
                // the owner-provided `primaryImage` and `priceFrom` fields.
                primary_image: None,
                price_from: None,
                created_at: item.created_at.to_rfc3339(),
                published_at: item.published_at.map(|value| value.to_rfc3339()),
            })
            .collect::<Vec<_>>();

        metrics::record_read_path_budget(
            "graphql",
            "commerce.products",
            requested_limit,
            per_page,
            items.len(),
        );

        Ok(GqlProductList {
            price_filter_available: None,
            items,
            total: products.total,
            page,
            per_page,
            has_next,
        })
    }

    /// Bounded owner directory and advisory impact; never authorizes a subsequent archive.
    async fn product_attribute_lifecycle(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        locale: String,
        attribute_id: Option<Uuid>,
        option_id: Option<Uuid>,
        #[graphql(default)] include_archived: bool,
    ) -> Result<Json<rustok_product_ports::AttributeLifecycleWorkspace>> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ, Permission::PRODUCTS_MANAGE],
            "Permission denied: products:read required",
        )?;
        let mut context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            &locale,
            "read_attribute_lifecycle",
        );
        for permission in &auth.permissions {
            context = context.with_claim(permission.to_string());
        }
        let port = product_schema_read_port(ctx, &context, "read_attribute_lifecycle")?;
        let result = port
            .read_attribute_lifecycle(
                context.clone(),
                rustok_product_ports::AttributeLifecycleRequest {
                    attribute_id,
                    option_id,
                    include_archived,
                },
            )
            .await
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &context,
                    error,
                    "read_attribute_lifecycle",
                ))
            })?;
        Ok(Json(result))
    }

    async fn product_attributes(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        locale: String,
    ) -> Result<GqlProductAttributeList> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;

        let locale = locale.trim();
        let port_context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            locale,
            "product_attributes",
        );
        let schema_read_port = product_schema_read_port(ctx, &port_context, "product_attributes")?;
        let items = schema_read_port
            .list_attributes(port_context.clone())
            .await
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    error,
                    "product_attributes",
                ))
            })?
            .into_iter()
            .map(Into::into)
            .collect::<Vec<_>>();

        Ok(GqlProductAttributeList {
            total: items.len() as u64,
            items,
        })
    }

    async fn catalog_categories(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        locale: String,
    ) -> Result<GqlCatalogCategoryList> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;

        let locale = locale.trim();
        let port_context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            locale,
            "catalog_categories",
        );
        let schema_read_port = product_schema_read_port(ctx, &port_context, "catalog_categories")?;
        let items = schema_read_port
            .list_categories(port_context.clone())
            .await
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    error,
                    "catalog_categories",
                ))
            })?
            .into_iter()
            .map(Into::into)
            .collect::<Vec<_>>();

        Ok(GqlCatalogCategoryList {
            total: items.len() as u64,
            items,
        })
    }

    /// Exact Product-owned SEO fields; no effective SEO override or locale fallback.
    async fn catalog_category_seo(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        category_id: Uuid,
        locale: String,
    ) -> Result<GqlCatalogCategorySeoSnapshot> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;
        let mut context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            &locale,
            "catalog_category_seo",
        );
        for permission in &auth.permissions {
            context = context.with_claim(permission.to_string());
        }
        product_schema_read_port(ctx, &context, "catalog_category_seo")?
            .read_category_seo(context.clone(), category_id)
            .await
            .map(Into::into)
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &context,
                    error,
                    "catalog_category_seo",
                ))
            })
    }

    /// Current exact localized category copy, including an absent locale and owner revision.
    async fn catalog_category_copy(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        category_id: Uuid,
        locale: String,
    ) -> Result<GqlCatalogCategoryCopySnapshot> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;
        let mut context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            &locale,
            "catalog_category_copy",
        );
        for permission in &auth.permissions {
            context = context.with_claim(permission.to_string());
        }
        product_schema_read_port(ctx, &context, "catalog_category_copy")?
            .read_category_copy(context.clone(), category_id)
            .await
            .map(Into::into)
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &context,
                    error,
                    "catalog_category_copy",
                ))
            })
    }

    /// Advisory deletion blockers; the owner repeats admission under write locks.
    async fn catalog_category_delete_preflight(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> Result<GqlCatalogCategoryDeletePreflight> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let mut context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            &tenant.default_locale,
            "catalog_category_delete_preflight",
        );
        for permission in &auth.permissions {
            context = context.with_claim(permission.to_string());
        }
        product_schema_read_port(ctx, &context, "catalog_category_delete_preflight")?
            .read_category_delete_preflight(context.clone(), category_id)
            .await
            .map(Into::into)
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &context,
                    error,
                    "catalog_category_delete_preflight",
                ))
            })
    }

    /// Current exact owner placement for a subsequent category move.
    async fn catalog_category_placement(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> Result<GqlCatalogCategoryPlacement> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let mut context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            &tenant.default_locale,
            "catalog_category_placement",
        );
        for permission in &auth.permissions {
            context = context.with_claim(permission.to_string());
        }
        product_schema_read_port(ctx, &context, "catalog_category_placement")?
            .read_category_placement(context.clone(), category_id)
            .await
            .map(Into::into)
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &context,
                    error,
                    "catalog_category_placement",
                ))
            })
    }

    /// Snapshot the exact owner revision and ordered destination siblings before a move.
    /// Omitted destinationParentId uses the current parent; explicit null selects the root.
    async fn catalog_category_move_snapshot(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        category_id: Uuid,
        destination_parent_id: MaybeUndefined<Uuid>,
    ) -> Result<GqlCatalogCategoryMoveSnapshot> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;
        let destination_parent_id = match destination_parent_id {
            MaybeUndefined::Undefined => None,
            MaybeUndefined::Null => Some(None),
            MaybeUndefined::Value(id) => Some(Some(id)),
        };
        let tenant = ctx.data::<TenantContext>()?;
        let mut context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            &tenant.default_locale,
            "catalog_category_move_snapshot",
        );
        for permission in &auth.permissions {
            context = context.with_claim(permission.to_string());
        }
        product_schema_read_port(ctx, &context, "catalog_category_move_snapshot")?
            .read_category_move_snapshot(context.clone(), category_id, destination_parent_id)
            .await
            .map(Into::into)
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &context,
                    error,
                    "catalog_category_move_snapshot",
                ))
            })
    }

    async fn product_attribute_schemas(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        locale: String,
    ) -> Result<GqlProductAttributeSchemaList> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;

        let locale = locale.trim();
        let port_context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            locale,
            "product_attribute_schemas",
        );
        let schema_read_port =
            product_schema_read_port(ctx, &port_context, "product_attribute_schemas")?;
        let items = schema_read_port
            .list_schemas(port_context.clone())
            .await
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    error,
                    "product_attribute_schemas",
                ))
            })?
            .into_iter()
            .map(Into::into)
            .collect::<Vec<_>>();

        Ok(GqlProductAttributeSchemaList {
            total: items.len() as u64,
            items,
        })
    }

    async fn product_effective_form(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        product_id: Option<Uuid>,
        category_id: Option<Uuid>,
        locale: String,
    ) -> Result<Option<GqlProductEffectiveForm>> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;

        let locale = locale.trim();
        let subject = match (product_id, category_id) {
            (Some(product_id), _) => {
                rustok_product_ports::ProductEffectiveFormSubject::Product { product_id }
            }
            (None, Some(category_id)) => {
                rustok_product_ports::ProductEffectiveFormSubject::Category { category_id }
            }
            (None, None) => {
                return Err(BoundaryError::new(
                    "Either product_id or category_id is required",
                ));
            }
        };
        let port_context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            locale,
            "product_effective_form",
        );
        let schema_read_port =
            product_schema_read_port(ctx, &port_context, "product_effective_form")?;
        let form = schema_read_port
            .read_effective_form(
                port_context.clone(),
                rustok_product_ports::ProductEffectiveFormRequest { subject },
            )
            .await
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    error,
                    "product_effective_form",
                ))
            })?;
        let Some(form) = form else {
            return Ok(None);
        };

        let attributes = form
            .attributes
            .into_iter()
            .map(|attribute| GqlProductEffectiveFormAttribute {
                attribute_id: attribute.attribute_id,
                code: attribute.code,
                label: attribute.label,
                value_type: attribute.value_type.as_str().to_string(),
                scope: attribute.scope.clone(),
                is_localized: attribute.is_localized,
                options: attribute
                    .options
                    .into_iter()
                    .map(|option| GqlProductAttributeOption {
                        id: option.id,
                        code: option.code,
                        label: option.label,
                        position: option.position,
                    })
                    .collect(),
                group_code: attribute.group_code,
                group_label: attribute.group_label,
                is_required: attribute.is_required,
                is_disabled: attribute.is_disabled,
                position: attribute.position,
                source: effective_attribute_source_name(attribute.source).to_string(),
                variant_axis_policy: attribute.variant_axis_policy.as_str().to_string(),
                default_variant_axis: attribute.default_variant_axis,
                validation: Json(attribute.validation),
            })
            .collect();

        Ok(Some(GqlProductEffectiveForm {
            category_id: form.category_id,
            attributes,
            detached_attribute_ids: form.detached_attribute_ids,
        }))
    }

    async fn product_attribute_values(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: String,
    ) -> Result<Vec<GqlProductAttributeValue>> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;

        let locale = locale.trim();
        let port_context = product_schema_read_port_context(
            ctx,
            tenant_id,
            rustok_api::PortActor::user(auth.user_id.to_string()),
            locale,
            "product_attribute_values",
        );
        let schema_read_port =
            product_schema_read_port(ctx, &port_context, "product_attribute_values")?;
        schema_read_port
            .read_product_attribute_values(
                port_context.clone(),
                rustok_product_ports::ProductAttributeValuesRequest { product_id },
            )
            .await
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    error,
                    "product_attribute_values",
                ))
            })
            .map(|items| items.into_iter().map(Into::into).collect())
    }

    async fn product_category_image(
        &self,
        ctx: &Context<'_>,
        locale: String,
        category_id: Uuid,
    ) -> Result<crate::graphql::category_image_admin::GqlProductCategoryImage> {
        crate::graphql::category_image_admin::read(ctx, &locale, category_id)
            .await
            .map_err(Into::into)
    }

    /// Catalog filters; `shopPreview` requests bounded category imagery instead of attribute options.
    async fn storefront_catalog_search_options(
        &self,
        ctx: &Context<'_>,
        locale: String,
        shop_preview: Option<bool>,
    ) -> Result<GqlProductCatalogSearchOptions> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        super::require_catalog_channel_enabled(ctx).await?;
        if locale.trim().is_empty() {
            return Err(BoundaryError::new("locale is required"));
        }
        let locale = rustok_api::normalize_locale_tag(&locale)
            .ok_or_else(|| BoundaryError::new("Invalid storefront locale"))?;

        let tenant = ctx.data::<TenantContext>()?;
        let locale = storefront_catalog_locale(ctx, Some(&locale), tenant);
        let port_context = product_schema_read_port_context(
            ctx,
            tenant.id,
            rustok_api::PortActor::service("commerce-storefront-graphql"),
            &locale,
            "storefront_catalog_search_options",
        );
        let schema_read_port =
            product_schema_read_port(ctx, &port_context, "storefront_catalog_search_options")?;
        let categories = schema_read_port
            .list_categories(port_context.clone())
            .await
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    error,
                    "storefront_catalog_search_options",
                ))
            })?;
        let categories = rustok_product_ports::storefront_category_options(categories);
        let mut images = if shop_preview == Some(true) {
            crate::graphql::product_media::shop_category_images(
                ctx,
                port_context.clone(),
                &categories,
            )
            .await
        } else {
            Default::default()
        };
        let category_options = categories
            .into_iter()
            .map(|category| GqlProductCatalogSearchOption {
                image_url: images.remove(&category.value),
                value: category.value,
                label: category.label,
                name: Some(category.name),
                parent_id: category.parent_id,
            })
            .collect();
        let attribute_options = if shop_preview == Some(true) {
            Vec::new()
        } else {
            schema_read_port
                .list_attributes(port_context.clone())
                .await
                .map_err(|error| {
                    FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                        &port_context,
                        error,
                        "storefront_catalog_search_options",
                    ))
                })?
                .into_iter()
                .filter_map(|attribute| attribute.into_search_filter_option())
                .map(|(value, label)| GqlProductCatalogSearchOption {
                    value,
                    label,
                    name: None,
                    parent_id: None,
                    image_url: None,
                })
                .collect()
        };

        Ok(GqlProductCatalogSearchOptions {
            category_options,
            attribute_options,
        })
    }

    /// Catalog-authoritative published product detail.
    ///
    /// Variant `prices` here are compatibility snapshots for catalog/product
    /// consumers; pricing-authoritative reads live under `storefrontPricingProduct`.
    async fn storefront_product(
        &self,
        ctx: &Context<'_>,
        id: Option<Uuid>,
        handle: Option<String>,
        locale: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlProduct>> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        super::require_catalog_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        if tenant_id.is_some_and(|requested_tenant_id| requested_tenant_id != tenant.id) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Storefront catalog reads must use the current tenant",
            ));
        }
        let tenant_id = tenant.id;
        let locale = storefront_catalog_locale(ctx, locale.as_deref(), tenant);
        let public_channel_slug = request_public_channel_slug(ctx);
        let subject = match (id, handle.as_deref().map(str::trim)) {
            (Some(product_id), _) => {
                rustok_product_ports::StorefrontProductProjectionSubject::ProductId { product_id }
            }
            (None, Some(handle)) if !handle.is_empty() => {
                rustok_product_ports::StorefrontProductProjectionSubject::Handle {
                    handle: handle.to_string(),
                }
            }
            _ => {
                return Err(BoundaryError::new(
                    "Either `id` or non-empty `handle` is required",
                ));
            }
        };
        let port_context = rustok_api::PortContext::new(
            tenant_id.to_string(),
            rustok_api::PortActor::service("commerce-storefront-graphql"),
            locale.as_str(),
            format!("commerce-graphql-product:legacy-storefront-product:{tenant_id}"),
        )
        .with_deadline(std::time::Duration::from_secs(2));
        let port_context = public_channel_slug
            .as_deref()
            .map(|channel| port_context.clone().with_channel(channel))
            .unwrap_or(port_context);
        let product_read_port = crate::graphql_runtime::selected_product_detail_port(ctx)
            .ok_or_else(|| {
                crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    rustok_api::PortError::unavailable(
                        "product.catalog_read_unavailable",
                        "Product read provider is unavailable",
                    ),
                    "legacy_storefront_product",
                )
            })?;
        let product = product_read_port
            .read_storefront_detail(
                port_context.clone(),
                rustok_product_ports::StorefrontProductProjectionRequest {
                    subject,
                    locale: Some(locale.clone()),
                    fallback_locale: Some(tenant.default_locale.clone()),
                    public_channel_slug,
                },
            )
            .await
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    error,
                    "legacy_storefront_product",
                ))
            })?;

        Ok(product.map(|mut product| {
            let admitted = product.tenant_id == tenant_id
                && product.status == rustok_product_ports::ProductStatus::Active
                && product.published_at.is_some()
                && id.is_none_or(|expected| product.id == expected);
            let tags = if admitted {
                std::mem::take(&mut product.storefront_catalog_tags)
            } else {
                Vec::new()
            };
            let mut view = GqlProduct::from(product);
            view.storefront_brand_locale = admitted.then_some(locale);
            view.catalog_tags = tags
                .into_iter()
                .filter_map(|tag| {
                    let name = tag.name.trim();
                    (!tag.id.is_nil() && !name.is_empty()).then(|| GqlStorefrontCatalogTag {
                        id: tag.id,
                        name: name.to_owned(),
                    })
                })
                .collect();
            view
        }))
    }

    async fn storefront_products(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        tenant_id: Option<Uuid>,
        filter: Option<StorefrontProductsFilter>,
    ) -> Result<GqlProductList> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        super::require_catalog_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        if tenant_id.is_some_and(|requested_tenant_id| requested_tenant_id != tenant.id) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Storefront catalog reads must use the current tenant",
            ));
        }
        let tenant_id = tenant.id;
        let locale = storefront_catalog_locale(ctx, locale.as_deref(), tenant);
        let filter = filter.unwrap_or(StorefrontProductsFilter {
            vendor: None,
            product_type: None,
            search: None,
            page: Some(1),
            per_page: Some(12),
        });
        let requested_limit = filter.per_page;
        let page = filter.page.unwrap_or(1);
        let per_page = filter.per_page.unwrap_or(12);
        if page == 0 || per_page == 0 || per_page > 48 {
            return Err(BoundaryError::new(
                "page must be at least 1 and per_page must be between 1 and 48",
            ));
        }
        let public_channel_slug = request_public_channel_slug(ctx);
        let port_context = rustok_api::PortContext::new(
            tenant_id.to_string(),
            rustok_api::PortActor::service("commerce-storefront-graphql"),
            locale.as_str(),
            format!("commerce-graphql-product:legacy-storefront-products:{page}:{per_page}"),
        )
        .with_deadline(std::time::Duration::from_secs(2));
        let port_context = public_channel_slug
            .as_deref()
            .map(|channel| port_context.clone().with_channel(channel))
            .unwrap_or(port_context);
        let product_read_port = crate::graphql_runtime::selected_product_catalog_read_port(ctx)
            .ok_or_else(|| {
                crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    rustok_api::PortError::unavailable(
                        "product.catalog_read_unavailable",
                        "Product read provider is unavailable",
                    ),
                    "legacy_storefront_products",
                )
            })?;
        let products = product_read_port
            .list_legacy_storefront_products(
                port_context.clone(),
                rustok_product_ports::LegacyStorefrontProductsRequest {
                    locale: Some(locale),
                    fallback_locale: Some(tenant.default_locale.clone()),
                    public_channel_slug,
                    vendor: filter.vendor,
                    product_type: filter.product_type,
                    search: filter.search,
                    page,
                    per_page,
                },
            )
            .await
            .map_err(|error| {
                FieldError::from(crate::graphql::product_catalog::product_catalog_port_error(
                    &port_context,
                    error,
                    "legacy_storefront_products",
                ))
            })?;
        let total = products.total;
        let items = products
            .items
            .into_iter()
            .map(|item| GqlProductListItem {
                id: item.id,
                status: item.status.into(),
                title: item.title,
                handle: item.handle,
                seller_id: item.seller_id,
                vendor: item.vendor,
                product_type: item.product_type,
                shipping_profile_slug: Some(item.shipping_profile_slug),
                tags: item.tags,
                // Legacy REST-catalog projection: the storefront price/image
                // snapshot belongs to `storefrontProductCatalog`, which carries
                // the owner-provided `primaryImage` and `priceFrom` fields.
                primary_image: None,
                price_from: None,
                created_at: item.created_at.to_rfc3339(),
                published_at: item.published_at.map(|value| value.to_rfc3339()),
            })
            .collect::<Vec<_>>();

        metrics::record_read_path_budget(
            "graphql",
            "commerce.storefront_products",
            requested_limit,
            per_page,
            items.len(),
        );

        Ok(GqlProductList {
            price_filter_available: None,
            items,
            total,
            page,
            per_page,
            has_next: page * per_page < total,
        })
    }
}

async fn load_storefront_customer_order(
    tenant: &TenantContext,
    ctx: &Context<'_>,
    tenant_id: Uuid,
    order_id: Uuid,
    locale: &str,
) -> Result<Option<OrderResponse>> {
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    let customer = read_customer_projection_by_user(ctx, tenant_id, auth)
        .await
        .map_err(|error| match error.code.as_str() {
            "customer.customer_by_user_not_found" => {
                <FieldError as GraphQLError>::unauthenticated()
            }
            _ => async_graphql::Error::new(error.message),
        })?;

    const OPERATION: &str = "read_order_projection";
    let context = order_query_context(ctx, tenant_id, Some(locale), OPERATION, order_id);
    let request = ReadOrderProjectionRequest {
        order_id,
        tenant_default_locale: Some(tenant.default_locale.clone()),
    };
    let order = match order_query_read_port(ctx)
        .read_order_projection(context.clone(), request.clone())
        .await
    {
        Ok(order) => {
            validate_order_projection_response(tenant_id, &request, &order)
                .map_err(|error| order_query_port_error(&context, OPERATION, error))?;
            order
        }
        Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(order_query_port_error(&context, OPERATION, error)),
    };

    if order.customer_id != Some(customer.id) {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Order does not belong to the current customer",
        ));
    }

    Ok(Some(order))
}

fn normalize_pricing_channel_slug(channel_slug: Option<&str>) -> Option<String> {
    channel_slug
        .map(str::trim)
        .map(|value| value.to_ascii_lowercase())
}

fn build_pricing_resolution_context(
    currency_code: Option<String>,
    region_id: Option<Uuid>,
    price_list_id: Option<Uuid>,
    channel_id: Option<Uuid>,
    channel_slug: Option<String>,
    quantity: Option<i32>,
) -> Result<Option<rustok_pricing::PriceResolutionContext>> {
    let currency_code = match currency_code.map(|value| value.trim().to_ascii_uppercase()) {
        Some(value) if value.len() == 3 && value.chars().all(|ch| ch.is_ascii_alphabetic()) => {
            value
        }
        Some(_) => {
            return Err(BoundaryError::new("currency_code must be a 3-letter code"));
        }
        None if region_id.is_some() || price_list_id.is_some() || quantity.is_some() => {
            return Err(BoundaryError::new(
                "currency_code is required for pricing resolution context",
            ));
        }
        None => return Ok(None),
    };
    let quantity = match quantity {
        Some(value) if value < 1 => {
            return Err(BoundaryError::new("quantity must be at least 1"));
        }
        Some(value) => value,
        None => 1,
    };

    Ok(Some(rustok_pricing::PriceResolutionContext {
        currency_code,
        region_id,
        price_list_id,
        channel_id,
        channel_slug: normalize_pricing_channel_slug(channel_slug.as_deref()),
        quantity: Some(quantity),
    }))
}

async fn attach_effective_prices(
    pricing_read_port: &dyn PricingReadPort,
    port_context: rustok_api::PortContext,
    detail: &mut GqlPricingProductDetail,
    context: &rustok_pricing::PriceResolutionContext,
) -> Result<()> {
    // An empty Product has no quotable SKU; do not turn an invalid empty batch into success.
    if detail.variants.is_empty() {
        return Err(BoundaryError::new("Product has no SKU to quote"));
    }
    let snapshot = pricing_read_port
        .resolve_product_prices(
            port_context,
            ResolveProductPricesRequest {
                product_id: Some(detail.id),
                variant_ids: detail.variants.iter().map(|variant| variant.id).collect(),
                pricing: context.clone(),
            },
        )
        .await
        .map_err(|error| async_graphql::Error::new(error.message))?;
    let mut quotes = snapshot
        .items
        .into_iter()
        .map(|item| (item.variant_id, item.price))
        .collect::<std::collections::BTreeMap<_, _>>();
    for variant in &mut detail.variants {
        variant.effective_price = quotes
            .remove(&variant.id)
            .ok_or_else(|| BoundaryError::new("SKU pricing projection is incomplete"))?
            .map(Into::into);
    }
    detail.resolution_context = Some(snapshot.context.into());
    detail.resolved_at = Some(snapshot.resolved_at.to_rfc3339());
    Ok(())
}

fn pricing_active_lists_port_context(
    tenant_id: Uuid,
    request_context: Option<&RequestContext>,
    default_locale: &str,
    channel_slug: Option<&str>,
) -> rustok_api::PortContext {
    let context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        rustok_api::PortActor::service("rustok-commerce.pricing-query"),
        request_context
            .map(|context| context.locale.as_str())
            .unwrap_or(default_locale),
        "pricing-active-lists",
    )
    .with_deadline(std::time::Duration::from_secs(2));
    channel_slug
        .map(|channel| context.clone().with_channel(channel))
        .unwrap_or(context)
}

fn pricing_admin_product_port_context(
    tenant_id: Uuid,
    auth: Option<&AuthContext>,
    request_context: Option<&RequestContext>,
    locale: &str,
    pricing_context: Option<&rustok_pricing::PriceResolutionContext>,
    product_id: Uuid,
) -> rustok_api::PortContext {
    let actor = auth
        .map(|auth| rustok_api::PortActor::user(auth.user_id.to_string()))
        .unwrap_or_else(|| rustok_api::PortActor::service("rustok-commerce.pricing-query"));
    let mut context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        actor,
        locale,
        request_context
            .map(|request| request.correlation_id.clone())
            .unwrap_or_else(|| format!("admin-pricing-product:{product_id}")),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    if let Some(auth) = auth {
        context.claims.extend(auth.scopes.clone());
        context
            .claims
            .extend(auth.permissions.iter().map(ToString::to_string));
    }
    pricing_context
        .and_then(|context| context.channel_slug.as_deref())
        .map(|channel| context.clone().with_channel(channel))
        .unwrap_or(context)
}

fn pricing_storefront_product_port_context(
    tenant_id: Uuid,
    locale: &str,
    channel_slug: Option<&str>,
    request_context: Option<&RequestContext>,
) -> rustok_api::PortContext {
    let context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        rustok_api::PortActor::service("rustok-commerce.pricing-query"),
        locale,
        request_context
            .map(|request| request.correlation_id.clone())
            .unwrap_or_else(|| "storefront-pricing-product".to_string()),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    channel_slug
        .map(|channel| context.clone().with_channel(channel))
        .unwrap_or(context)
}

fn localized_product_response(
    mut product: crate::dto::ProductResponse,
    locale: &str,
    default_locale: &str,
) -> crate::dto::ProductResponse {
    let selected_translation =
        pick_response_translation(&product.translations, locale, default_locale)
            .cloned()
            .into_iter()
            .collect::<Vec<_>>();
    if !selected_translation.is_empty() {
        product.translations = selected_translation;
    }
    product
}

fn pick_response_translation<'a>(
    translations: &'a [crate::dto::ProductTranslationResponse],
    locale: &str,
    default_locale: &str,
) -> Option<&'a crate::dto::ProductTranslationResponse> {
    translations
        .iter()
        .find(|translation| locale_tags_match(&translation.locale, locale))
        .or_else(|| {
            (!locale_tags_match(default_locale, locale)).then(|| {
                translations
                    .iter()
                    .find(|translation| locale_tags_match(&translation.locale, default_locale))
            })?
        })
        .or_else(|| translations.first())
}

fn effective_attribute_source_name(
    source: rustok_product_ports::EffectiveAttributeSource,
) -> &'static str {
    match source {
        rustok_product_ports::EffectiveAttributeSource::Schema => "schema",
        rustok_product_ports::EffectiveAttributeSource::Inherited => "inherited",
        rustok_product_ports::EffectiveAttributeSource::CloneSnapshot => "clone_snapshot",
        rustok_product_ports::EffectiveAttributeSource::CategoryLocal => "category_local",
    }
}

fn request_public_channel_slug(ctx: &Context<'_>) -> Option<String> {
    ctx.data_opt::<RequestContext>()
        .and_then(public_channel_slug_from_request)
}

pub(super) async fn resolve_cart_shipping_channel(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    cart: &crate::dto::CartResponse,
) -> Result<Option<String>> {
    let channel_admission = crate::graphql_runtime::selected_channel_admission_port(ctx);
    crate::storefront_channel::resolve_cart_channel_with_port(
        channel_admission.as_deref(),
        &graphql_cart_port_context(tenant_id, cart.id),
        cart,
    )
    .await
    .map_err(super::query_error_boundary::shipping_channel_port_error)
}

async fn resolve_optional_storefront_customer_id(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    auth: Option<&AuthContext>,
) -> Result<Option<Uuid>> {
    let Some(auth) = auth else {
        return Ok(None);
    };

    match read_customer_projection_by_user(ctx, tenant_id, auth).await {
        Ok(customer) => Ok(Some(customer.id)),
        Err(error) if error.code == "customer.customer_by_user_not_found" => Ok(None),
        Err(error) => Err(async_graphql::Error::new(error.message)),
    }
}

fn graphql_cart_port_context(tenant_id: Uuid, cart_id: Uuid) -> rustok_api::PortContext {
    rustok_api::PortContext::new(
        tenant_id.to_string(),
        rustok_api::PortActor::service("rustok-commerce.graphql"),
        "en",
        format!("storefront-cart:{cart_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(2))
}

fn ensure_storefront_cart_access(
    cart: &crate::dto::CartResponse,
    customer_id: Option<Uuid>,
) -> Result<()> {
    if let Some(expected_customer_id) = cart.customer_id {
        if customer_id.is_none() {
            return Err(<FieldError as GraphQLError>::unauthenticated());
        }
        if customer_id != Some(expected_customer_id) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Cart belongs to another customer",
            ));
        }
    }

    Ok(())
}

async fn resolve_storefront_context(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    region_id: Option<Uuid>,
    country_code: Option<String>,
    locale: Option<String>,
    currency_code: Option<String>,
) -> Result<crate::dto::StoreContextResponse> {
    let request = ctx.data_opt::<RequestContext>();
    let locale = locale.or_else(|| request.map(|request| request.locale.clone()));
    let region = crate::graphql_runtime::selected_region_read_port(ctx);
    StoreContextService::with_selected_ports(
        crate::graphql_runtime::selected_channel_locales(ctx),
        region,
    )
    .resolve_context(
        tenant_id,
        request.and_then(|request| request.channel_id),
        request.and_then(|request| request.channel_slug.as_deref()),
        crate::dto::ResolveStoreContextInput {
            region_id,
            country_code,
            locale,
            currency_code,
        },
    )
    .await
    .map_err(map_storefront_query_context_error)
}

fn map_storefront_query_context_error(error: crate::StoreContextError) -> BoundaryError {
    use crate::StoreContextError;
    let boundary = match error {
        StoreContextError::ChannelBoundary {
            retryable: true, ..
        }
        | StoreContextError::RegionBoundary {
            retryable: true, ..
        }
        | StoreContextError::Database(_) => BoundaryError::Public {
            message: "Store context is temporarily unavailable",
            code: "STORE_CONTEXT_TEMPORARILY_UNAVAILABLE",
            retryable: true,
        },
        StoreContextError::Validation(_) | StoreContextError::CurrencyRegionMismatch { .. } => {
            BoundaryError::Public {
                message: "Store context request is invalid",
                code: "STORE_CONTEXT_REQUEST_INVALID",
                retryable: false,
            }
        }
        _ => BoundaryError::Public {
            message: "Store context could not be resolved safely",
            code: "STORE_CONTEXT_RESOLUTION_FAILED",
            retryable: false,
        },
    };
    boundary
}

fn resolve_commerce_graphql_locale(
    ctx: &Context<'_>,
    requested: Option<&str>,
    tenant_default_locale: &str,
) -> String {
    requested
        .map(str::trim)
        .filter(|locale| !locale.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            ctx.data_opt::<RequestContext>()
                .map(|request| request.locale.clone())
        })
        .unwrap_or_else(|| tenant_default_locale.to_string())
}
