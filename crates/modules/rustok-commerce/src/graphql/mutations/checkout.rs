use async_graphql::{Context, ErrorExtensions, Object, Result};
use rustok_api::Permission;
use rustok_api::{
    AuthContext, PortActor, PortContext, PortError, PortErrorKind, RequestContext,
    graphql::require_module_enabled,
};
use rustok_cart_ports::CartStorefrontReadRequest;
use rustok_fulfillment_ports::{
    CreateAdminShippingOptionRequest, DeactivateAdminShippingOptionRequest,
    ReactivateAdminShippingOptionRequest, UpdateAdminShippingOptionRequest,
};
use rustok_payment_ports::{
    PaymentCollectionCreateOrReuseRequest, ReusablePaymentCollectionByCartRequest,
};
use uuid::Uuid;

use crate::ShippingProfileService;

use super::super::{MODULE_SLUG, current_tenant_scope, require_commerce_permission, types::*};
use super::helpers::*;

fn shipping_option_command_context(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    shipping_option_id: Option<Uuid>,
    operation: &'static str,
) -> Result<PortContext> {
    let auth = ctx.data::<AuthContext>()?;
    let request = ctx.data_opt::<RequestContext>();
    if auth.tenant_id != tenant_id || request.is_some_and(|request| request.tenant_id != tenant_id)
    {
        return Err(async_graphql::Error::new(
            "Shipping option command must use the authenticated tenant",
        )
        .into());
    }
    // The resolver has already checked the effective permission for the operation.
    let permission = if shipping_option_id.is_some() {
        Permission::FULFILLMENTS_UPDATE
    } else {
        Permission::FULFILLMENTS_CREATE
    };
    let locale = request
        .map(|request| request.locale.as_str())
        .filter(|locale| !locale.trim().is_empty())
        .unwrap_or("und");
    let resource_id = shipping_option_id.unwrap_or(tenant_id);
    let context = PortContext::new(
        tenant_id.to_string(),
        auth.port_actor(),
        locale,
        format!("commerce-graphql-shipping-option-command:{operation}:{resource_id}"),
    )
    .with_idempotency_key(Uuid::new_v4().to_string())
    .with_deadline(std::time::Duration::from_secs(2))
    .with_claim(permission.to_string());
    Ok(
        match request.and_then(|request| request.channel_slug.as_deref()) {
            Some(channel) => context.with_channel(channel),
            None => context,
        },
    )
}

fn storefront_payment_collection_actor(auth: Option<&AuthContext>) -> PortActor {
    auth.map(|auth| PortActor::user(auth.user_id.to_string()))
        .unwrap_or_else(|| {
            PortActor::service("rustok-commerce.graphql-storefront-payment-collection")
        })
}

fn storefront_payment_collection_locale(request: &RequestContext) -> &str {
    if request.locale.trim().is_empty() {
        "und"
    } else {
        request.locale.as_str()
    }
}

fn storefront_payment_collection_read_context(
    tenant_id: Uuid,
    cart_id: Uuid,
    request: &RequestContext,
    auth: Option<&AuthContext>,
) -> PortContext {
    let context = PortContext::new(
        tenant_id.to_string(),
        storefront_payment_collection_actor(auth),
        storefront_payment_collection_locale(request),
        format!("commerce-graphql-storefront-payment-collection-read:{cart_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    match request.channel_slug.as_deref() {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

fn storefront_payment_collection_command_context(
    tenant_id: Uuid,
    cart_id: Uuid,
    request: &RequestContext,
    auth: Option<&AuthContext>,
) -> PortContext {
    let context = PortContext::new(
        tenant_id.to_string(),
        storefront_payment_collection_actor(auth),
        storefront_payment_collection_locale(request),
        format!("commerce-graphql-storefront-payment-collection:{cart_id}"),
    )
    .with_idempotency_key(format!("graphql-storefront-payment-collection:{cart_id}"))
    .with_deadline(std::time::Duration::from_secs(2));
    match request.channel_slug.as_deref() {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

#[derive(Default)]
pub struct CommerceCheckoutMutation;

#[Object]
impl CommerceCheckoutMutation {
    async fn create_storefront_payment_collection(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        input: CreateStorefrontPaymentCollectionInput,
    ) -> Result<GqlPaymentCollection> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::super::require_storefront_channel_enabled(ctx).await?;

        let request_context = ctx.data::<RequestContext>()?;
        let tenant_id =
            current_tenant_scope(ctx, tenant_id, "Storefront payment collection creation")?;
        let cart_storefront_port = crate::graphql_runtime::selected_cart_storefront_port(ctx)?;
        let cart = cart_storefront_port
            .read_storefront_cart(
                storefront_cart_port_context(
                    tenant_id,
                    request_context,
                    ctx.data_opt::<AuthContext>(),
                    input.cart_id,
                    "read",
                    false,
                ),
                CartStorefrontReadRequest {
                    cart_id: input.cart_id,
                },
            )
            .await
            .map_err(cart_port_error)?;
        let customer_id =
            resolve_optional_storefront_customer_id(ctx, tenant_id, ctx.data_opt::<AuthContext>())
                .await?;
        ensure_storefront_cart_access(&cart, customer_id)?;
        let cart = reprice_storefront_cart_line_items(
            crate::graphql_runtime::selected_pricing_read_port(ctx),
            tenant_id,
            request_context,
            cart_storefront_port.as_ref(),
            cart,
        )
        .await?;
        let read_context = storefront_payment_collection_read_context(
            tenant_id,
            cart.id,
            request_context,
            ctx.data_opt::<AuthContext>(),
        );
        let read_request = ReusablePaymentCollectionByCartRequest { cart_id: cart.id };
        let existing = crate::graphql_runtime::payment_read_runtime_from_context(ctx)
            .cart_read_port()
            .find_reusable_collection_by_cart(read_context.clone(), read_request.clone())
            .await
            .map_err(|error| {
                payment_collection_owner_graphql_error(
                    &read_context,
                    cart.id,
                    "find_reusable_collection_by_cart",
                    error,
                )
            })?;
        crate::storefront_checkout_runtime::validate_storefront_reusable_payment_collection(
            tenant_id,
            cart.id,
            cart.customer_id,
            &existing,
        )
        .map_err(|error| {
            payment_collection_owner_graphql_error(
                &read_context,
                cart.id,
                "find_reusable_collection_by_cart",
                error,
            )
        })?;
        if let Some(existing) = existing {
            return Ok(existing.into());
        }

        let region_read_port = crate::graphql_runtime::selected_region_read_port(ctx);
        let store_context = crate::StoreContextService::with_selected_ports(
            crate::graphql_runtime::selected_storefront_languages(ctx),
            region_read_port,
        )
        .resolve_cart_context(tenant_id, &cart, &request_context.locale)
        .await
        .map_err(|error| {
            let retryable = match error {
                crate::StoreContextError::TenantBoundary { retryable, .. }
                | crate::StoreContextError::RegionBoundary { retryable, .. } => retryable,
                _ => true,
            };
            tracing::error!(
                tenant_non_nil = !tenant_id.is_nil(),
                cart_non_nil = !cart.id.is_nil(),
                retryable,
                operation = "resolve_store_context",
                "storefront payment collection context resolution failed"
            );
            async_graphql::Error::new("Store context is temporarily unavailable").extend_with(
                |_, extensions| {
                    extensions.set("code", "store_context_unavailable");
                    extensions.set("retryable", retryable);
                },
            )
        })?;

        let command_context = storefront_payment_collection_command_context(
            tenant_id,
            cart.id,
            request_context,
            ctx.data_opt::<AuthContext>(),
        );
        let collection = crate::graphql_runtime::payment_command_runtime_from_context(ctx)
            .collection_create_or_reuse_port()
            .create_or_reuse_collection(
                command_context.clone(),
                PaymentCollectionCreateOrReuseRequest {
                    cart_id: Some(cart.id),
                    order_id: None,
                    customer_id: cart.customer_id,
                    currency_code: cart.currency_code.clone(),
                    amount: cart.total_amount,
                    metadata: merge_graphql_metadata(
                        parse_optional_metadata(input.metadata.as_deref())?,
                        cart_context_metadata(&cart, &store_context),
                    ),
                },
            )
            .await
            .map_err(|error| {
                payment_collection_owner_graphql_error(
                    &command_context,
                    cart.id,
                    "create_or_reuse_collection",
                    error,
                )
            })?;

        crate::storefront_checkout_runtime::validate_storefront_reusable_payment_collection(
            tenant_id,
            cart.id,
            cart.customer_id,
            &Some(collection.clone()),
        )
        .map_err(|error| {
            payment_collection_owner_graphql_error(
                &command_context,
                cart.id,
                "create_or_reuse_collection",
                error,
            )
        })?;
        Ok(collection.into())
    }

    async fn complete_storefront_checkout(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        idempotency_key: String,
        input: CompleteStorefrontCheckoutInput,
    ) -> Result<GqlCompleteCheckout> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::super::require_storefront_channel_enabled(ctx).await?;

        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let request_context = ctx.data::<RequestContext>()?;
        let event_bus = ctx.data::<rustok_core::events::TransactionalEventBus>()?;
        let tenant_id = current_tenant_scope(ctx, tenant_id, "Storefront checkout")?;
        let checkout_input = crate::dto::CompleteCheckoutInput {
            cart_id: input.cart_id,
            shipping_option_id: input.shipping_option_id,
            shipping_selections: input.shipping_selections.map(|items| {
                items
                    .into_iter()
                    .map(|item| crate::dto::CartShippingSelectionInput {
                        shipping_profile_slug: item.shipping_profile_slug,
                        seller_id: item.seller_id,
                        seller_scope: None,
                        selected_shipping_option_id: item.selected_shipping_option_id,
                    })
                    .collect()
            }),
            region_id: input.region_id,
            country_code: input.country_code,
            locale: input.locale,
            create_fulfillment: input.create_fulfillment.unwrap_or(true),
            metadata: parse_optional_metadata(input.metadata.as_deref())?,
        };
        let runtime =
            crate::storefront_checkout_runtime::StorefrontCheckoutRuntime::with_shipping_option_read_port(
                db.clone(),
                event_bus.clone(),
                crate::graphql_runtime::shipping_option_read_runtime_from_context(ctx).shipping_option_read_port(),
            )
            .with_checkout_order_lifecycle(
                crate::graphql_runtime::selected_checkout_order_lifecycle_from_context(ctx),
            )
            .with_fulfillment_execution_port(
                crate::graphql_runtime::selected_checkout_fulfillment_from_context(ctx),
            )
            .with_checkout_order_settlement(
                crate::graphql_runtime::selected_checkout_order_settlement_from_context(ctx),
            )
            .with_checkout_order_projection(
                crate::graphql_runtime::selected_checkout_order_projection_from_context(ctx),
            )
            .with_customer_read_port(crate::graphql_runtime::selected_customer_read_port(ctx))
            .with_product_catalog_read_port(
                crate::graphql_runtime::selected_product_catalog_read_port(ctx),
            )
            .with_pricing_read_port(crate::graphql_runtime::selected_pricing_read_port(ctx))
            .with_storefront_languages(crate::graphql_runtime::selected_storefront_languages(ctx))
            .with_region_read_port(crate::graphql_runtime::selected_region_read_port(ctx))
            .with_checkout_inventory(
                ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                    .and_then(|inputs| {
                        crate::graphql_runtime::selected_checkout_inventory_from_host(inputs.host())
                    }),
            )
            .with_order_compensation_port(
                ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                    .and_then(|inputs| {
                        crate::graphql_runtime::selected_order_compensation_from_host(inputs.host())
                    }),
            )
            .with_payment_execution_port(
                crate::graphql_runtime::selected_checkout_payment_execution_from_context(ctx),
            )
            .with_cart_checkout_admission(
                crate::graphql_runtime::selected_checkout_cart_admission_from_context(ctx),
            )
            .with_cart_transaction(
                crate::graphql_runtime::selected_checkout_cart_transaction_from_context(ctx),
            )
            .with_payment_admission_fence(
                crate::graphql_runtime::selected_checkout_payment_admission_fence_from_context(ctx),
            )
            .with_payment_compensation_port(
                crate::graphql_runtime::selected_checkout_payment_compensation_from_context(ctx),
            )
            .with_stored_channel_admission(
                crate::graphql_runtime::selected_channel_admission_port(ctx),
            );
        #[cfg(feature = "marketplace-financial")]
        let runtime = runtime.with_marketplace_financial(
            ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                .and_then(|inputs| inputs.shared_get::<crate::MarketplaceFinancialRuntime>()),
        );
        let response = crate::services::storefront_staged_checkout_runtime::complete_storefront_checkout_input(
            &runtime,
            tenant_id,
            request_context,
            ctx.data_opt::<AuthContext>().cloned(),
            idempotency_key,
            checkout_input,
        )
        .await
        .map_err(storefront_checkout_graphql_error)?;

        Ok(response.into())
    }

    async fn create_shipping_option(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        input: CreateShippingOptionInputObject,
    ) -> Result<GqlShippingOption> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_CREATE],
            "Permission denied: fulfillments:create required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Shipping option creation")?;

        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        validate_shipping_option_profile_inputs(
            db,
            tenant_id,
            input.allowed_shipping_profile_slugs.as_deref(),
        )
        .await?;
        let request = CreateAdminShippingOptionRequest {
            input: crate::dto::CreateShippingOptionInput {
                translations: input
                    .translations
                    .into_iter()
                    .map(|translation| crate::dto::ShippingOptionTranslationInput {
                        locale: translation.locale,
                        name: translation.name,
                    })
                    .collect(),
                currency_code: input.currency_code,
                amount: parse_decimal(&input.amount)?,
                provider_id: input.provider_id,
                allowed_shipping_profile_slugs: input.allowed_shipping_profile_slugs,
                metadata: parse_optional_metadata(input.metadata.as_deref())?,
            },
        };
        let command_context =
            shipping_option_command_context(ctx, tenant_id, None, "create_shipping_option")?;
        let option =
            crate::graphql_runtime::shipping_option_admin_command_runtime_from_context(ctx)
                .command_port()
                .create_shipping_option(command_context.clone(), request)
                .await
                .map_err(|error| {
                    checkout_boundary::shipping_option_port_error(
                        &command_context,
                        "create_admin_shipping_option",
                        error,
                    )
                })?;

        Ok(option.into())
    }

    async fn update_shipping_option(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
        input: UpdateShippingOptionInputObject,
    ) -> Result<GqlShippingOption> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_UPDATE],
            "Permission denied: fulfillments:update required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Shipping option update")?;

        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        validate_shipping_option_profile_inputs(
            db,
            tenant_id,
            input.allowed_shipping_profile_slugs.as_deref(),
        )
        .await?;
        let request = UpdateAdminShippingOptionRequest {
            shipping_option_id: id,
            input: crate::dto::UpdateShippingOptionInput {
                translations: input.translations.map(|translations| {
                    translations
                        .into_iter()
                        .map(|translation| crate::dto::ShippingOptionTranslationInput {
                            locale: translation.locale,
                            name: translation.name,
                        })
                        .collect()
                }),
                expected_translation_revision: input.expected_translation_revision,
                currency_code: input.currency_code,
                amount: parse_optional_decimal(input.amount.as_deref())?,
                provider_id: input.provider_id,
                allowed_shipping_profile_slugs: input.allowed_shipping_profile_slugs,
                metadata: input
                    .metadata
                    .as_deref()
                    .map(|value| {
                        serde_json::from_str(value)
                            .map_err(|_| async_graphql::Error::new("Invalid JSON metadata payload"))
                    })
                    .transpose()?,
            },
        };
        let command_context =
            shipping_option_command_context(ctx, tenant_id, Some(id), "update_shipping_option")?;
        let option =
            crate::graphql_runtime::shipping_option_admin_command_runtime_from_context(ctx)
                .command_port()
                .update_shipping_option(command_context.clone(), request)
                .await
                .map_err(|error| {
                    checkout_boundary::shipping_option_port_error(
                        &command_context,
                        "update_admin_shipping_option",
                        error,
                    )
                })?;

        Ok(option.into())
    }

    async fn create_shipping_profile(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        input: CreateShippingProfileInputObject,
    ) -> Result<GqlShippingProfile> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_CREATE],
            "Permission denied: fulfillments:create required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Shipping profile creation")?;

        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let profile = ShippingProfileService::new(db.clone())
            .create_shipping_profile(
                tenant_id,
                crate::dto::CreateShippingProfileInput {
                    slug: input.slug,
                    translations: input
                        .translations
                        .into_iter()
                        .map(|translation| crate::dto::ShippingProfileTranslationInput {
                            locale: translation.locale,
                            name: translation.name,
                            description: translation.description,
                        })
                        .collect(),
                    metadata: parse_optional_metadata(input.metadata.as_deref())?,
                },
            )
            .await?;

        Ok(profile.into())
    }

    async fn update_shipping_profile(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
        input: UpdateShippingProfileInputObject,
    ) -> Result<GqlShippingProfile> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_UPDATE],
            "Permission denied: fulfillments:update required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Shipping profile update")?;

        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let profile = ShippingProfileService::new(db.clone())
            .update_shipping_profile(
                tenant_id,
                id,
                crate::dto::UpdateShippingProfileInput {
                    slug: input.slug,
                    translations: input.translations.map(|translations| {
                        translations
                            .into_iter()
                            .map(|translation| crate::dto::ShippingProfileTranslationInput {
                                locale: translation.locale,
                                name: translation.name,
                                description: translation.description,
                            })
                            .collect()
                    }),
                    metadata: if input.metadata.is_some() {
                        Some(parse_optional_metadata(input.metadata.as_deref())?)
                    } else {
                        None
                    },
                },
            )
            .await?;

        Ok(profile.into())
    }

    async fn deactivate_shipping_profile(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<GqlShippingProfile> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_UPDATE],
            "Permission denied: fulfillments:update required",
        )?;
        let tenant_id =
            current_tenant_scope(ctx, Some(tenant_id), "Shipping profile deactivation")?;

        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let profile = ShippingProfileService::new(db.clone())
            .deactivate_shipping_profile(tenant_id, id)
            .await?;

        Ok(profile.into())
    }

    async fn reactivate_shipping_profile(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<GqlShippingProfile> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_UPDATE],
            "Permission denied: fulfillments:update required",
        )?;
        let tenant_id =
            current_tenant_scope(ctx, Some(tenant_id), "Shipping profile reactivation")?;

        let db = ctx.data::<sea_orm::DatabaseConnection>()?;
        let profile = ShippingProfileService::new(db.clone())
            .reactivate_shipping_profile(tenant_id, id)
            .await?;

        Ok(profile.into())
    }

    async fn deactivate_shipping_option(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<GqlShippingOption> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_UPDATE],
            "Permission denied: fulfillments:update required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Shipping option deactivation")?;

        let request = DeactivateAdminShippingOptionRequest {
            shipping_option_id: id,
        };
        let command_context = shipping_option_command_context(
            ctx,
            tenant_id,
            Some(id),
            "deactivate_shipping_option",
        )?;
        let option =
            crate::graphql_runtime::shipping_option_admin_command_runtime_from_context(ctx)
                .command_port()
                .deactivate_shipping_option(command_context.clone(), request)
                .await
                .map_err(|error| {
                    checkout_boundary::shipping_option_port_error(
                        &command_context,
                        "deactivate_admin_shipping_option",
                        error,
                    )
                })?;

        Ok(option.into())
    }

    async fn reactivate_shipping_option(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<GqlShippingOption> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::FULFILLMENTS_UPDATE],
            "Permission denied: fulfillments:update required",
        )?;
        let tenant_id = current_tenant_scope(ctx, Some(tenant_id), "Shipping option reactivation")?;

        let request = ReactivateAdminShippingOptionRequest {
            shipping_option_id: id,
        };
        let command_context = shipping_option_command_context(
            ctx,
            tenant_id,
            Some(id),
            "reactivate_shipping_option",
        )?;
        let option =
            crate::graphql_runtime::shipping_option_admin_command_runtime_from_context(ctx)
                .command_port()
                .reactivate_shipping_option(command_context.clone(), request)
                .await
                .map_err(|error| {
                    checkout_boundary::shipping_option_port_error(
                        &command_context,
                        "reactivate_admin_shipping_option",
                        error,
                    )
                })?;

        Ok(option.into())
    }
}

fn storefront_checkout_graphql_error(
    error: crate::services::storefront_staged_checkout_runtime::StorefrontStagedCheckoutRuntimeError,
) -> async_graphql::Error {
    let code = error.public_code();
    let message = error.public_message();
    let retryable = error.retryable();
    async_graphql::Error::new(message).extend_with(|_, extensions| {
        extensions.set("code", code);
        extensions.set("retryable", retryable);
    })
}

fn payment_collection_port_graphql_policy(
    error: &PortError,
) -> (&'static str, &'static str, bool, bool, &'static str) {
    match &error.kind {
        PortErrorKind::Validation => (
            "payment_request_invalid",
            "Payment collection request is invalid",
            false,
            false,
            "validation",
        ),
        PortErrorKind::NotFound => (
            "payment_resource_not_found",
            "Payment resource was not found",
            false,
            false,
            "not_found",
        ),
        PortErrorKind::Conflict if error.code == "payment.provider_rejected" => (
            "payment_provider_rejected",
            "Payment provider rejected the requested operation",
            false,
            false,
            "provider_rejected",
        ),
        PortErrorKind::Conflict if error.code == "payment.provider_outcome_unknown" => (
            "payment_reconciliation_required",
            "Payment operation requires reconciliation",
            false,
            true,
            "provider_outcome_unknown",
        ),
        PortErrorKind::Conflict => (
            "payment_state_conflict",
            "Payment lifecycle conflicts with the requested operation",
            false,
            false,
            "state_conflict",
        ),
        PortErrorKind::Unavailable
            if error.code == "payment.database_unavailable"
                || error.code == "payment.cart_read_unavailable" =>
        {
            (
                "payment_storage_unavailable",
                "Payment service is temporarily unavailable",
                true,
                false,
                "database",
            )
        }
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            "payment_temporarily_unavailable",
            "Payment service is temporarily unavailable",
            true,
            false,
            "temporarily_unavailable",
        ),
        PortErrorKind::InvariantViolation if error.code == "payment.provider_invalid_response" => (
            "payment_reconciliation_required",
            "Payment operation requires reconciliation",
            false,
            true,
            "provider_invalid_response",
        ),
        PortErrorKind::InvariantViolation if error.code == "payment.provider_not_configured" => (
            "payment_temporarily_unavailable",
            "Payment service is temporarily unavailable",
            true,
            false,
            "provider_configuration",
        ),
        PortErrorKind::Forbidden | PortErrorKind::InvariantViolation => (
            "payment_operation_failed",
            "Payment operation could not be completed safely",
            false,
            false,
            "owner_operation_failed",
        ),
    }
}

fn payment_collection_owner_graphql_error(
    context: &PortContext,
    cart_id: Uuid,
    operation: &'static str,
    error: PortError,
) -> async_graphql::Error {
    let (code, message, retryable, reconciliation_required, error_kind) =
        payment_collection_port_graphql_policy(&error);
    tracing::error!(
        owner = "rustok_payment.payment_collection_port",
        operation,
        correlation_id = %context.correlation_id,
        tenant_id_present = !context.tenant_id.is_empty(),
        actor_kind = ?context.actor.kind,
        actor_id_present = !context.actor.id.is_empty(),
        cart_id_non_nil = !cart_id.is_nil(),
        channel_present = context.channel.is_some(),
        locale_length = context.locale.chars().count(),
        deadline_ms = ?context.deadline_ms,
        owner_error_kind = ?error.kind,
        owner_code_length = error.code.chars().count(),
        error_kind,
        public_code = code,
        retryable,
        reconciliation_required,
        boundary = "commerce_graphql_storefront_payment_collection",
        "commerce GraphQL storefront payment collection owner call failed"
    );
    async_graphql::Error::new(message).extend_with(|_, extensions| {
        extensions.set("code", code);
        extensions.set("retryable", retryable);
        extensions.set("reconciliation_required", reconciliation_required);
    })
}
