use futures_util::future::try_join_all;
use rustok_api::{
    PLATFORM_FALLBACK_LOCALE, PortContext, PortError, PortErrorKind, normalize_locale_tag,
};
use rustok_cart_ports::{
    CartMarketplaceLineSnapshot, CartResponse, ListMarketplaceCartLineSnapshotsRequest,
    MarketplaceCartSnapshotReadPort, PreparedCartCheckoutSnapshot,
};
use rustok_fulfillment_ports::{ReadShippingOptionProjectionRequest, ShippingOptionReadPort};
use rustok_inventory_ports::{InventoryAvailabilityRequest, InventoryReservationPort};
use rustok_product_ports::{
    ProductCatalogReadPort, ProductProjectionRequest, VariantProductProjectionRequest,
};
use sea_orm::DatabaseConnection;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    CompleteCheckoutInput, CreateOrderAdjustmentInput, CreateOrderInput, CreateOrderLineItemInput,
    CreateOrderTaxLineInput, ResolveStoreContextInput,
};
use crate::storefront_channel::{
    is_metadata_visible_for_public_channel, normalize_public_channel_slug,
};
use crate::storefront_shipping::is_shipping_option_compatible_with_profiles;

use super::{
    CheckoutError, CheckoutFulfillmentPlan, CheckoutFulfillmentPlanItem,
    CheckoutMarketplaceLineSnapshot, CheckoutOrderPlanPayload, CheckoutResult, StoreContextService,
};

const CHECKOUT_PLAN_MARKETPLACE_SNAPSHOT_BOUNDARY: &str =
    "commerce_checkout_plan_marketplace_snapshot";
const MARKETPLACE_SNAPSHOT_OWNER: &str = "rustok_cart";
const MARKETPLACE_SNAPSHOT_OPERATION: &str = "list_marketplace_line_snapshots";
const CHECKOUT_PLAN_PRODUCT_PROJECTION_BOUNDARY: &str = "commerce_checkout_plan_product_projection";
const PRODUCT_PROJECTION_OWNER: &str = "rustok_product";
const PRODUCT_PROJECTION_READ_OPERATION: &str = "read_product_projection";
const VARIANT_PRODUCT_PROJECTION_READ_OPERATION: &str = "read_variant_product_projection";
const CHECKOUT_PLAN_INVENTORY_BOUNDARY: &str = "commerce_checkout_plan_inventory";
const INVENTORY_OWNER: &str = "rustok_inventory";
const INVENTORY_AVAILABILITY_OPERATION: &str = "check_availability";

pub struct CheckoutPlanBuilder {
    db: DatabaseConnection,
    stored_channel_admission: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    inventory_availability_port: Arc<dyn InventoryReservationPort>,
    product_catalog_read_port: Arc<dyn ProductCatalogReadPort>,
    marketplace_snapshot_read_port: Arc<dyn MarketplaceCartSnapshotReadPort>,
    shipping_option_read_port: Arc<dyn ShippingOptionReadPort>,
    context_service: StoreContextService,
}

impl CheckoutPlanBuilder {
    pub fn new(
        db: DatabaseConnection,
        storefront_languages: rustok_api::StorefrontLanguages,
        region_read_port: Arc<dyn rustok_region_ports::RegionReadPort>,
        inventory_availability_port: Arc<dyn InventoryReservationPort>,
        product_catalog_read_port: Arc<dyn ProductCatalogReadPort>,
        marketplace_snapshot_read_port: Arc<dyn MarketplaceCartSnapshotReadPort>,
    ) -> Self {
        Self::with_selected_region(
            db,
            Some(storefront_languages),
            Some(region_read_port),
            inventory_availability_port,
            product_catalog_read_port,
            marketplace_snapshot_read_port,
        )
    }

    pub(crate) fn with_selected_region(
        db: DatabaseConnection,
        storefront_languages: Option<rustok_api::StorefrontLanguages>,
        region_read_port: Option<Arc<dyn rustok_region_ports::RegionReadPort>>,
        inventory_availability_port: Arc<dyn InventoryReservationPort>,
        product_catalog_read_port: Arc<dyn ProductCatalogReadPort>,
        marketplace_snapshot_read_port: Arc<dyn MarketplaceCartSnapshotReadPort>,
    ) -> Self {
        Self {
            db: db.clone(),
            stored_channel_admission: None,
            inventory_availability_port,
            product_catalog_read_port,
            marketplace_snapshot_read_port,
            shipping_option_read_port: rustok_cart::CartShippingRuntime::default().reader(),
            context_service: StoreContextService::with_selected_ports(
                storefront_languages,
                region_read_port,
            ),
        }
    }

    pub fn with_stored_channel_admission(
        mut self,
        owner: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    ) -> Self {
        self.stored_channel_admission = owner;
        self
    }

    pub fn with_shipping_option_read_port(
        mut self,
        shipping_option_read_port: Arc<dyn ShippingOptionReadPort>,
    ) -> Self {
        self.shipping_option_read_port = shipping_option_read_port;
        self
    }

    pub async fn build(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        input: &CompleteCheckoutInput,
        snapshot: &PreparedCartCheckoutSnapshot,
    ) -> CheckoutResult<CheckoutOrderPlanPayload> {
        if tenant_id.is_nil() {
            return Err(CheckoutError::Validation(
                "tenant_id must not be nil UUID".to_string(),
            ));
        }
        if operation_id.is_nil() {
            return Err(CheckoutError::Validation(
                "operation_id must not be nil UUID".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            actor_id = %actor_id,
            operation_id = %operation_id,
            cart_id = %input.cart_id,
            "CheckoutPlanBuilder::build entry"
        );
        input
            .validate()
            .map_err(|error| CheckoutError::Validation(error.to_string()))?;
        let cart = &snapshot.cart;
        if cart.id != input.cart_id || cart.tenant_id != tenant_id {
            return Err(CheckoutError::Validation(
                "prepared cart snapshot does not match the checkout request".to_string(),
            ));
        }
        if cart.status != "checking_out" {
            return Err(CheckoutError::CartNotReady(cart.id));
        }
        if cart.line_items.is_empty() {
            return Err(CheckoutError::EmptyCart(cart.id));
        }
        super::checkout_catalog::variant_demands(cart)?;
        if self
            .context_service
            .selected_storefront_languages()
            .is_none()
        {
            return Err(CheckoutError::BoundaryFailure {
                stage: "resolve_context",
                kind: PortErrorKind::Unavailable,
                code: "commerce.checkout_tenant_read_failed".into(),
                message: "Checkout tenant context could not be resolved".into(),
                retryable: true,
            });
        }

        let marketplace_snapshot_context = marketplace_snapshot_context(
            tenant_id,
            actor_id,
            cart,
            normalize_public_channel_slug(cart.channel_slug.as_deref()).as_deref(),
        );
        let marketplace_snapshots = tokio::time::timeout(
            Duration::from_millis(marketplace_snapshot_context.deadline_ms.unwrap_or_default()),
            self.marketplace_snapshot_read_port
                .list_marketplace_line_snapshots(
                    marketplace_snapshot_context.clone(),
                    ListMarketplaceCartLineSnapshotsRequest { cart_id: cart.id },
                ),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "cart.marketplace_snapshot_read_timeout",
                "Cart marketplace read deadline exceeded",
            )
        })
        .and_then(|result| result)
        .and_then(|response| response.into_validated_snapshots(cart))
        .map_err(|error| {
            checkout_plan_marketplace_snapshot_boundary_error(&marketplace_snapshot_context, error)
        })?;
        let marketplace_lines = build_marketplace_plan_lines(cart, marketplace_snapshots)?;
        let marketplace_sellers = marketplace_lines
            .iter()
            .map(|line| (line.order_line_index, line.snapshot.seller_id.to_string()))
            .collect::<HashMap<_, _>>();

        let public_channel_slug = self
            .validate_cart_inventory(tenant_id, actor_id, cart)
            .await?;
        let context = self
            .context_service
            .resolve_context(
                tenant_id,
                ResolveStoreContextInput {
                    region_id: cart.region_id.or(input.region_id),
                    country_code: cart.country_code.clone().or(input.country_code.clone()),
                    locale: cart.locale_code.clone().or(input.locale.clone()),
                    currency_code: Some(cart.currency_code.clone()),
                },
            )
            .await
            .map_err(|error| match error {
                super::StoreContextError::TenantBoundary {
                    kind, retryable, ..
                } => CheckoutError::BoundaryFailure {
                    stage: "resolve_context",
                    kind,
                    code: "commerce.checkout_tenant_read_failed".into(),
                    message: "Checkout tenant context could not be resolved".into(),
                    retryable,
                },
                super::StoreContextError::RegionBoundary {
                    kind, retryable, ..
                } => CheckoutError::BoundaryFailure {
                    stage: "resolve_context",
                    kind,
                    code: "commerce.checkout_region_read_failed".into(),
                    message: "Checkout regional context could not be resolved".into(),
                    retryable,
                },
                other => stage_error("resolve_context")(other),
            })?;
        self.validate_delivery_groups(
            tenant_id,
            actor_id,
            cart,
            context.locale.as_str(),
            Some(context.default_locale.as_str()),
            public_channel_slug.as_deref(),
        )
        .await?;

        let checkout_metadata = merge_metadata(
            input.metadata.clone(),
            json!({
                "checkout": {
                    "operation_id": operation_id,
                    "snapshot_hash": snapshot.snapshot_hash.clone(),
                }
            }),
        );
        let order_metadata = merge_metadata(
            checkout_metadata.clone(),
            json!({
                "cart_context": {
                    "region_id": cart.region_id,
                    "country_code": cart.country_code.clone(),
                    "locale": context.locale.clone(),
                    "currency_code": context.currency_code.clone(),
                    "selected_shipping_option_id": cart.selected_shipping_option_id,
                    "email": cart.email.clone(),
                }
            }),
        );
        let fulfillment_plans = if input.create_fulfillment {
            build_fulfillment_plans(cart, input.metadata.clone())?
        } else {
            Vec::new()
        };

        Ok(CheckoutOrderPlanPayload {
            inventory_owner: super::checkout_order_plan::EMBEDDED_CHECKOUT_INVENTORY_OWNER.into(),
            order_input: CreateOrderInput {
                customer_id: cart.customer_id,
                currency_code: cart.currency_code.clone(),
                shipping_total: cart.shipping_total,
                line_items: cart
                    .line_items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| CreateOrderLineItemInput {
                        product_id: item.product_id,
                        variant_id: item.variant_id,
                        fulfillment_requirement: match item.fulfillment_requirement {
                            rustok_cart_ports::CartLineFulfillmentRequirement::Digital => {
                                rustok_order_ports::OrderLineFulfillmentRequirement::Digital
                            }
                            rustok_cart_ports::CartLineFulfillmentRequirement::Physical => {
                                rustok_order_ports::OrderLineFulfillmentRequirement::Physical
                            }
                        },
                        shipping_profile_slug: item.shipping_profile_slug.clone(),
                        seller_id: marketplace_sellers
                            .get(&index)
                            .cloned()
                            .or_else(|| item.seller_id.clone()),
                        sku: item.sku.clone(),
                        title: item.title.clone(),
                        quantity: item.quantity,
                        unit_price: item.unit_price,
                        metadata: merge_metadata(
                            strip_marketplace_identity(item.metadata.clone()),
                            json!({
                                "checkout": {
                                    "cart_line_item_id": item.id,
                                }
                            }),
                        ),
                    })
                    .collect(),
                adjustments: order_adjustments(cart),
                tax_lines: order_tax_lines(cart),
                metadata: order_metadata,
            },
            channel_id: cart.channel_id,
            channel_slug: cart.channel_slug.clone(),
            context,
            create_fulfillment: input.create_fulfillment && !fulfillment_plans.is_empty(),
            fulfillment_plans,
            marketplace_lines,
            checkout_metadata,
        })
    }

    async fn validate_cart_inventory(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        cart: &CartResponse,
    ) -> CheckoutResult<Option<String>> {
        let demands = super::checkout_catalog::variant_demands(cart)?;
        let channel_context = port_context(tenant_id, actor_id, cart, None, "channel");
        let public_channel_slug = crate::storefront_channel::resolve_cart_channel_with_port(
            self.stored_channel_admission.as_deref(),
            &channel_context,
            cart,
        )
        .await
        .map_err(|error| boundary_error("read_checkout_channel", error))?;
        let product_futures = demands
            .iter()
            .map(|demand| {
                let variant_id = demand.variant_id;
                let product_id = demand.product_id;
                let port = self.product_catalog_read_port.clone();
                let product_context =
                    product_context(tenant_id, actor_id, cart, public_channel_slug.as_deref());
                async move {
                    let product = match product_id {
                        Some(product_id) => port
                            .read_product_projection(
                                product_context.clone(),
                                ProductProjectionRequest {
                                    product_id,
                                    locale: cart.locale_code.clone(),
                                    fallback_locale: None,
                                },
                            )
                            .await
                            .map_err(|error| {
                                checkout_plan_product_projection_boundary_error(
                                    &product_context,
                                    PRODUCT_PROJECTION_READ_OPERATION,
                                    error,
                                )
                            })?,
                        None => port
                            .read_variant_product_projection(
                                product_context.clone(),
                                VariantProductProjectionRequest {
                                    variant_id,
                                    locale: cart.locale_code.clone(),
                                    fallback_locale: None,
                                },
                            )
                            .await
                            .map_err(|error| {
                                checkout_plan_product_projection_boundary_error(
                                    &product_context,
                                    VARIANT_PRODUCT_PROJECTION_READ_OPERATION,
                                    error,
                                )
                            })?,
                    };
                    Ok::<_, CheckoutError>(product)
                }
            })
            .collect::<Vec<_>>();
        let mut products = try_join_all(product_futures).await?.into_iter();
        for demand in demands.iter() {
            let product = products.next().ok_or_else(|| {
                boundary_error(
                    "read_checkout_product_projection",
                    PortError::invariant_violation(
                        "checkout.product_projection_identity_lost",
                        "checkout product projections must preserve demand order",
                    ),
                )
            })?;
            for line_item in demand.line_items.iter() {
                super::checkout_catalog::validate_variant_line(
                    tenant_id,
                    line_item,
                    &product,
                    public_channel_slug.as_deref(),
                )?;
            }
        }
        let channel_slug_for_inventory = public_channel_slug.clone();
        let inventory_futures = demands.iter().map(|demand| {
            let variant_id = demand.variant_id;
            let quantity = demand.quantity;
            let port = self.inventory_availability_port.clone();
            let channel_slug = channel_slug_for_inventory.clone();
            let inventory_context =
                inventory_context(tenant_id, actor_id, cart, channel_slug_for_inventory.as_deref());
            async move {
                let availability = port
                    .check_availability(
                        inventory_context.clone(),
                        InventoryAvailabilityRequest {
                            variant_id,
                            requested_quantity: demand.quantity,
                            channel_slug,
                        },
                    )
                    .await
                    .map_err(|error| {
                        checkout_plan_inventory_boundary_error(&inventory_context, error)
                    })?;
                super::checkout_catalog::validate_inventory_observation(
                    &availability,
                    variant_id,
                    quantity,
                )
                .map_err(|error| checkout_plan_inventory_boundary_error(&inventory_context, error))?;
                if !availability.available {
                    return Err(CheckoutError::Validation(format!(
                        "Variant {variant_id} does not have enough available inventory for the cart channel"
                    )));
                }
                Ok::<_, CheckoutError>(())
            }
        }).collect::<Vec<_>>();
        try_join_all(inventory_futures).await?;
        Ok(public_channel_slug)
    }

    async fn validate_delivery_groups(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        cart: &CartResponse,
        requested_locale: &str,
        tenant_default_locale: Option<&str>,
        public_channel_slug: Option<&str>,
    ) -> CheckoutResult<()> {
        let validated_groups: Vec<(Uuid, PortContext)> = cart
            .delivery_groups
            .iter()
            .map(|group| {
                let id = group.selected_shipping_option_id.ok_or_else(|| {
                    CheckoutError::Validation(format!(
                        "Delivery group {} does not have a selected shipping option",
                        group.shipping_profile_slug
                    ))
                })?;
                let ctx = port_context(
                    tenant_id,
                    actor_id,
                    cart,
                    public_channel_slug,
                    "shipping-option",
                );
                Ok::<_, CheckoutError>((id, ctx))
            })
            .collect::<CheckoutResult<Vec<_>>>()?;
        let shipping_futures = validated_groups
            .into_iter()
            .map(|(id, ctx)| {
                let port = self.shipping_option_read_port.clone();
                let requested_locale = requested_locale.to_string();
                let tenant_default_locale = tenant_default_locale.map(|s| s.to_string());
                async move {
                    let option = port
                        .read_shipping_option_projection(
                            ctx.clone(),
                            ReadShippingOptionProjectionRequest {
                                shipping_option_id: id,
                                requested_locale: Some(requested_locale),
                                tenant_default_locale,
                            },
                        )
                        .await
                        .map_err(|error| {
                            checkout_plan_shipping_option_boundary_error(&ctx, error)
                        })?;
                    Ok::<_, CheckoutError>(option)
                }
            })
            .collect::<Vec<_>>();
        let options = try_join_all(shipping_futures).await?;
        for (delivery_group, option) in cart.delivery_groups.iter().zip(options.iter()) {
            if option.tenant_id != tenant_id
                || Some(option.id) != delivery_group.selected_shipping_option_id
                || !option.active
            {
                return Err(CheckoutError::BoundaryFailure {
                    stage: "load_shipping_option",
                    kind: PortErrorKind::InvariantViolation,
                    code: "commerce.checkout_shipping_option_scope_unverified".to_string(),
                    message: "Shipping option owner returned an invalid checkout projection"
                        .to_string(),
                    retryable: false,
                });
            }
            if !option
                .currency_code
                .eq_ignore_ascii_case(&cart.currency_code)
            {
                return Err(CheckoutError::Validation(format!(
                    "Shipping option {} uses currency {}, expected {}",
                    option.id, option.currency_code, cart.currency_code
                )));
            }
            if !is_metadata_visible_for_public_channel(&option.metadata, public_channel_slug) {
                return Err(CheckoutError::Validation(format!(
                    "Shipping option {} is not available for the cart channel",
                    option.id
                )));
            }
            let required_profiles = BTreeSet::from([delivery_group.shipping_profile_slug.clone()]);
            if !is_shipping_option_compatible_with_profiles(option, &required_profiles) {
                return Err(CheckoutError::Validation(format!(
                    "Shipping option {} is not compatible with delivery group {}",
                    option.id, delivery_group.shipping_profile_slug
                )));
            }
        }
        Ok(())
    }

    pub fn db(&self) -> &DatabaseConnection {
        &self.db
    }
}

fn build_marketplace_plan_lines(
    cart: &CartResponse,
    snapshots: Vec<CartMarketplaceLineSnapshot>,
) -> CheckoutResult<Vec<CheckoutMarketplaceLineSnapshot>> {
    let mut snapshots = snapshots
        .into_iter()
        .map(|snapshot| (snapshot.cart_line_item_id, snapshot))
        .collect::<HashMap<_, _>>();
    let mut result = Vec::new();

    for (order_line_index, line) in cart.line_items.iter().enumerate() {
        let snapshot = snapshots.remove(&line.id);
        let has_legacy_marketplace_identity = line
            .seller_id
            .as_deref()
            .is_some_and(|s| Uuid::parse_str(s).is_ok())
            || line.metadata.get("marketplace").is_some()
            || line
                .metadata
                .get("seller_id")
                .and_then(|v| v.as_str())
                .is_some_and(|s| Uuid::parse_str(s).is_ok())
            || line
                .metadata
                .get("seller")
                .and_then(|v| v.get("id"))
                .and_then(|v| v.as_str())
                .is_some_and(|s| Uuid::parse_str(s).is_ok());
        let Some(snapshot) = snapshot else {
            if has_legacy_marketplace_identity {
                return Err(CheckoutError::Validation(format!(
                    "Cart line {} has marketplace identity but no typed marketplace snapshot",
                    line.id
                )));
            }
            continue;
        };
        let expected_subtotal = i64::from(line.quantity)
            .checked_mul(snapshot.unit_amount)
            .ok_or_else(|| {
                CheckoutError::Validation(format!(
                    "Typed marketplace snapshot subtotal overflow for cart line {}",
                    line.id
                ))
            })?;
        if line.product_id != Some(snapshot.master_product_id)
            || line.variant_id != Some(snapshot.master_variant_id)
            || expected_subtotal != snapshot.subtotal_amount
        {
            return Err(CheckoutError::Validation(format!(
                "Cart line {} no longer matches its typed marketplace snapshot",
                line.id
            )));
        }
        if let Some(expected_seller_id) = line
            .seller_id
            .as_deref()
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            if expected_seller_id != snapshot.seller_id {
                return Err(CheckoutError::Validation(format!(
                    "Cart line {} marketplace snapshot seller {} does not match line seller {}",
                    line.id, snapshot.seller_id, expected_seller_id
                )));
            }
        }
        result.push(CheckoutMarketplaceLineSnapshot {
            order_line_index,
            snapshot,
        });
    }

    if let Some(orphan) = snapshots.values().next() {
        return Err(CheckoutError::Validation(format!(
            "Typed marketplace snapshot references missing cart line {}",
            orphan.cart_line_item_id
        )));
    }
    Ok(result)
}

fn strip_marketplace_identity(metadata: Value) -> Value {
    match metadata {
        Value::Object(mut metadata) => {
            metadata.remove("marketplace");
            metadata.remove("seller");
            metadata.remove("seller_id");
            Value::Object(metadata)
        }
        metadata => metadata,
    }
}

fn build_fulfillment_plans(
    cart: &CartResponse,
    metadata: Value,
) -> CheckoutResult<Vec<CheckoutFulfillmentPlan>> {
    cart.delivery_groups
        .iter()
        .map(|group| {
            let items = group
                .line_item_ids
                .iter()
                .map(|cart_line_item_id| {
                    let line = cart
                        .line_items
                        .iter()
                        .find(|line| line.id == *cart_line_item_id)
                        .ok_or_else(|| {
                            CheckoutError::Validation(format!(
                                "delivery group references missing cart line {cart_line_item_id}"
                            ))
                        })?;
                    Ok(CheckoutFulfillmentPlanItem {
                        cart_line_item_id: line.id,
                        quantity: line.quantity,
                        metadata: json!({
                            "source_cart_line_item_id": line.id,
                            "shipping_profile_slug": group.shipping_profile_slug.clone(),
                            "seller_id": group.seller_id.clone(),
                        }),
                    })
                })
                .collect::<CheckoutResult<Vec<_>>>()?;
            Ok(CheckoutFulfillmentPlan {
                shipping_option_id: group.selected_shipping_option_id,
                carrier: None,
                tracking_number: None,
                items,
                metadata: merge_metadata(
                    metadata.clone(),
                    json!({
                        "delivery_group": {
                            "shipping_profile_slug": group.shipping_profile_slug.clone(),
                            "seller_id": group.seller_id.clone(),
                            "line_item_ids": group.line_item_ids.clone(),
                        }
                    }),
                ),
            })
        })
        .collect()
}

fn order_adjustments(cart: &CartResponse) -> Vec<CreateOrderAdjustmentInput> {
    cart.adjustments
        .iter()
        .map(|adjustment| CreateOrderAdjustmentInput {
            line_item_index: adjustment.line_item_id.and_then(|line_item_id| {
                cart.line_items
                    .iter()
                    .position(|item| item.id == line_item_id)
            }),
            source_type: adjustment.source_type.clone(),
            source_id: adjustment.source_id.clone(),
            amount: adjustment.amount,
            metadata: adjustment.metadata.clone(),
        })
        .collect()
}

fn order_tax_lines(cart: &CartResponse) -> Vec<CreateOrderTaxLineInput> {
    cart.tax_lines
        .iter()
        .map(|line| CreateOrderTaxLineInput {
            line_item_index: line.line_item_id.and_then(|line_item_id| {
                cart.line_items
                    .iter()
                    .position(|item| item.id == line_item_id)
            }),
            shipping_option_id: line.shipping_option_id,
            description: line.description.clone(),
            provider_id: line.provider_id.clone(),
            rate: line.rate,
            amount: line.amount,
            currency_code: line.currency_code.clone(),
            metadata: line.metadata.clone(),
        })
        .collect()
}

fn merge_metadata(base: Value, patch: Value) -> Value {
    match (base, patch) {
        (Value::Object(mut base), Value::Object(patch)) => {
            for (key, value) in patch {
                base.insert(key, value);
            }
            Value::Object(base)
        }
        (_, patch) => patch,
    }
}

fn marketplace_snapshot_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    cart: &CartResponse,
    channel_slug: Option<&str>,
) -> PortContext {
    port_context(
        tenant_id,
        actor_id,
        cart,
        channel_slug,
        "marketplace-snapshot",
    )
}

fn product_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    cart: &CartResponse,
    channel_slug: Option<&str>,
) -> PortContext {
    port_context(tenant_id, actor_id, cart, channel_slug, "product")
}

fn inventory_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    cart: &CartResponse,
    channel_slug: Option<&str>,
) -> PortContext {
    port_context(tenant_id, actor_id, cart, channel_slug, "inventory")
}

fn port_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    cart: &CartResponse,
    channel_slug: Option<&str>,
    boundary: &str,
) -> PortContext {
    let locale = cart
        .locale_code
        .as_deref()
        .and_then(normalize_locale_tag)
        .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
    let context = PortContext::new(
        tenant_id.to_string(),
        super::checkout_catalog::checkout_actor(actor_id),
        locale,
        format!("checkout:{}:{boundary}", cart.id),
    )
    .with_deadline(Duration::from_secs(2));
    match channel_slug {
        Some(channel_slug) => context.with_channel(channel_slug),
        None => context,
    }
}

fn checkout_plan_marketplace_snapshot_boundary_error(
    context: &PortContext,
    error: PortError,
) -> CheckoutError {
    log_checkout_plan_marketplace_snapshot_boundary_failure(context, &error);
    boundary_error("read_marketplace_cart_snapshots", error)
}

fn log_checkout_plan_marketplace_snapshot_boundary_failure(
    context: &PortContext,
    error: &PortError,
) {
    match &error.kind {
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation => {
            tracing::error!(
                error = ?error,
                owner = MARKETPLACE_SNAPSHOT_OWNER,
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                operation = MARKETPLACE_SNAPSHOT_OPERATION,
                stage = "read_marketplace_cart_snapshots",
                code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = CHECKOUT_PLAN_MARKETPLACE_SNAPSHOT_BOUNDARY,
                "checkout plan marketplace snapshot owner boundary failed"
            );
        }
        _ => {
            tracing::warn!(
                error = ?error,
                owner = MARKETPLACE_SNAPSHOT_OWNER,
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                operation = MARKETPLACE_SNAPSHOT_OPERATION,
                stage = "read_marketplace_cart_snapshots",
                code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = CHECKOUT_PLAN_MARKETPLACE_SNAPSHOT_BOUNDARY,
                "checkout plan marketplace snapshot owner boundary was rejected"
            );
        }
    }
}

fn checkout_plan_product_projection_boundary_error(
    context: &PortContext,
    owner_operation: &'static str,
    error: PortError,
) -> CheckoutError {
    log_checkout_plan_product_projection_boundary_failure(context, owner_operation, &error);
    boundary_error("read_checkout_product_projection", error)
}

fn log_checkout_plan_product_projection_boundary_failure(
    context: &PortContext,
    owner_operation: &'static str,
    error: &PortError,
) {
    match &error.kind {
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation => {
            tracing::error!(
                error = ?error,
                owner = PRODUCT_PROJECTION_OWNER,
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                operation = owner_operation,
                stage = "read_checkout_product_projection",
                code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = CHECKOUT_PLAN_PRODUCT_PROJECTION_BOUNDARY,
                "checkout plan product projection owner boundary failed"
            );
        }
        _ => {
            tracing::warn!(
                error = ?error,
                owner = PRODUCT_PROJECTION_OWNER,
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                operation = owner_operation,
                stage = "read_checkout_product_projection",
                code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = CHECKOUT_PLAN_PRODUCT_PROJECTION_BOUNDARY,
                "checkout plan product projection owner boundary was rejected"
            );
        }
    }
}

fn checkout_plan_inventory_boundary_error(
    context: &PortContext,
    error: PortError,
) -> CheckoutError {
    log_checkout_plan_inventory_boundary_failure(context, &error);
    boundary_error("check_inventory_availability", error)
}

fn checkout_plan_shipping_option_boundary_error(
    context: &PortContext,
    error: PortError,
) -> CheckoutError {
    log_checkout_plan_shipping_option_boundary_failure(context, &error);
    boundary_error("load_shipping_option", error)
}

fn log_checkout_plan_shipping_option_boundary_failure(context: &PortContext, error: &PortError) {
    match &error.kind {
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation => {
            tracing::error!(
                error = ?error,
                owner = "rustok_fulfillment",
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                operation = "read_shipping_option_projection",
                stage = "load_shipping_option",
                code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = "commerce_checkout_plan_shipping_option",
                "checkout plan shipping-option owner boundary failed"
            );
        }
        _ => {
            tracing::warn!(
                error = ?error,
                owner = "rustok_fulfillment",
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                operation = "read_shipping_option_projection",
                stage = "load_shipping_option",
                code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = "commerce_checkout_plan_shipping_option",
                "checkout plan shipping-option owner boundary was rejected"
            );
        }
    }
}

fn log_checkout_plan_inventory_boundary_failure(context: &PortContext, error: &PortError) {
    match &error.kind {
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation => {
            tracing::error!(
                error = ?error,
                owner = INVENTORY_OWNER,
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                operation = INVENTORY_AVAILABILITY_OPERATION,
                stage = "check_inventory_availability",
                code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = CHECKOUT_PLAN_INVENTORY_BOUNDARY,
                "checkout plan inventory owner boundary failed"
            );
        }
        _ => {
            tracing::warn!(
                error = ?error,
                owner = INVENTORY_OWNER,
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                operation = INVENTORY_AVAILABILITY_OPERATION,
                stage = "check_inventory_availability",
                code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = CHECKOUT_PLAN_INVENTORY_BOUNDARY,
                "checkout plan inventory owner boundary was rejected"
            );
        }
    }
}

fn boundary_error(stage: &'static str, error: PortError) -> CheckoutError {
    CheckoutError::BoundaryFailure {
        stage,
        kind: error.kind,
        code: error.code,
        message: error.message,
        retryable: error.retryable,
    }
}

fn stage_error<E>(stage: &'static str) -> impl FnOnce(E) -> CheckoutError
where
    E: std::error::Error + Send + Sync + 'static,
{
    move |source| CheckoutError::StageFailure {
        stage,
        source: Box::new(source),
    }
}

#[cfg(test)]
#[path = "checkout_preflight_tests.rs"]
mod tests;
