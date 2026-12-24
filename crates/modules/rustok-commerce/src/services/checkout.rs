use thiserror::Error;
use tracing::instrument;
use uuid::Uuid;
use validator::Validate;

use futures_util::future::try_join_all;
use rustok_api::{PLATFORM_FALLBACK_LOCALE, normalize_locale_tag};
use rustok_api::{PortContext, PortError, PortErrorKind};
use rustok_cart::error::CartError;
use rustok_cart::{
    CartCheckoutLifecycleRequest, CartCheckoutPort, CartCheckoutSnapshotRequest,
    CartContextUpdateRequest,
};
use rustok_core::events::TransactionalEventBus;
use rustok_fulfillment::error::FulfillmentError;
use rustok_inventory_ports::{InventoryAvailabilityRequest, InventoryReservationPort};
use rustok_order::error::OrderError;
use rustok_payment::PaymentService;
use rustok_payment::error::PaymentError;
use rustok_payment::providers::{PaymentProviderOperationRequest, PaymentProviderRegistry};
use rustok_product_ports::{
    ProductCatalogReadPort, ProductProjectionRequest, VariantProductProjectionRequest,
};
use sea_orm::DatabaseConnection;
use std::{collections::BTreeSet, sync::Arc, time::Duration};

use crate::StoreContextService;
use crate::dto::{
    AuthorizePaymentInput, CancelPaymentInput, CompleteCheckoutInput, CompleteCheckoutResponse,
    CreateFulfillmentInput, CreateOrderAdjustmentInput, CreateOrderInput, CreateOrderLineItemInput,
    CreateOrderTaxLineInput, CreatePaymentCollectionInput, ResolveStoreContextInput,
    UpdateCartContextInput,
};
use crate::storefront_channel::is_metadata_visible_for_public_channel;
use crate::storefront_shipping::is_shipping_option_compatible_with_profiles;
use rustok_fulfillment::FulfillmentService;
use rustok_order::OrderService;

const MANUAL_PROVIDER_ID: &str = "manual";

#[derive(Debug, Error)]
pub enum CheckoutError {
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("cart {0} cannot be checked out in its current state")]
    CartNotReady(Uuid),
    #[error("checkout for cart {0} is already in progress")]
    CheckoutInProgress(Uuid),
    #[error("cart {0} has no line items")]
    EmptyCart(Uuid),
    #[error(
        "checkout boundary `{stage}` failed with `{code}` ({kind:?}, retryable={retryable}): {message}"
    )]
    BoundaryFailure {
        stage: &'static str,
        kind: PortErrorKind,
        code: String,
        message: String,
        retryable: bool,
    },
    #[error("checkout failed at stage `{stage}`: {source}")]
    StageFailure {
        stage: &'static str,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
}

pub type CheckoutResult<T> = Result<T, CheckoutError>;

pub struct CheckoutService {
    cart_checkout_port: Arc<dyn CartCheckoutPort>,
    inventory_reservation_port: Arc<dyn InventoryReservationPort>,
    product_catalog_read_port: Arc<dyn ProductCatalogReadPort>,
    order_service: OrderService,
    payment_service: PaymentService,
    payment_provider_registry: PaymentProviderRegistry,
    fulfillment_service: FulfillmentService,
    context_service: StoreContextService,
    stored_channel_admission: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
}

impl CheckoutService {
    pub fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        tenant_read: rustok_tenant_ports::TenantStorefrontReadBinding,
        region_read_port: Arc<dyn rustok_region_ports::RegionReadPort>,
        cart_checkout_port: Arc<dyn CartCheckoutPort>,
        inventory_reservation_port: Arc<dyn InventoryReservationPort>,
        product_catalog_read_port: Arc<dyn ProductCatalogReadPort>,
    ) -> Self {
        Self {
            cart_checkout_port,
            inventory_reservation_port,
            product_catalog_read_port,
            order_service: OrderService::new(db.clone(), event_bus),
            payment_service: PaymentService::new(db.clone()),
            payment_provider_registry: PaymentProviderRegistry::with_manual_provider(),
            fulfillment_service: FulfillmentService::new(db.clone()),
            context_service: StoreContextService::new(tenant_read, region_read_port),
            stored_channel_admission: None,
        }
    }

    pub fn with_order_native_runtime(
        mut self,
        runtime: Option<rustok_order::OrderServiceRuntime>,
    ) -> Self {
        self.order_service = self.order_service.with_native_runtime(runtime);
        self
    }

    pub fn with_stored_channel_admission(
        mut self,
        owner: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    ) -> Self {
        self.stored_channel_admission = owner;
        self
    }

    pub(crate) fn selected_stored_channel_admission(
        &self,
    ) -> Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>> {
        self.stored_channel_admission.clone()
    }

    pub(crate) fn selected_product_catalog_read_port(&self) -> Arc<dyn ProductCatalogReadPort> {
        self.product_catalog_read_port.clone()
    }

    pub(crate) fn selected_inventory_reservation_port(&self) -> Arc<dyn InventoryReservationPort> {
        self.inventory_reservation_port.clone()
    }

    pub(crate) fn selected_tenant_read_binding(
        &self,
    ) -> Option<rustok_tenant_ports::TenantStorefrontReadBinding> {
        self.context_service.selected_tenant_read_binding()
    }

    pub(crate) fn selected_region_read_port(
        &self,
    ) -> Option<Arc<dyn rustok_region_ports::RegionReadPort>> {
        self.context_service.selected_region_read_port()
    }

    /// Override provider registries assembled by runtime composition.
    ///
    /// Payment side effects remain synchronous checkout dependencies. Fulfillment
    /// label execution is owned by the durable paid-order listener and recovery worker
    /// after payment is committed.
    pub fn with_provider_registries(
        mut self,
        payment_provider_registry: PaymentProviderRegistry,
    ) -> Self {
        self.payment_provider_registry = payment_provider_registry;
        self
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, actor_id = %actor_id))]
    pub async fn complete_checkout(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CompleteCheckoutInput,
    ) -> CheckoutResult<CompleteCheckoutResponse> {
        if tenant_id.is_nil() {
            return Err(CheckoutError::Validation(
                "tenant_id must not be nil UUID".to_string(),
            ));
        }
        if input.cart_id.is_nil() {
            return Err(CheckoutError::Validation(
                "cart_id must not be nil UUID".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            actor_id = %actor_id,
            cart_id = %input.cart_id,
            locale = ?input.locale,
            "complete_checkout entry"
        );
        input
            .validate()
            .map_err(|error| CheckoutError::Validation(error.to_string()))?;

        let mut cart = self
            .cart_checkout_port
            .read_cart_checkout_snapshot(
                checkout_cart_port_context(
                    tenant_id,
                    actor_id,
                    input.cart_id,
                    input.locale.as_deref(),
                    None,
                    "read",
                    false,
                ),
                CartCheckoutSnapshotRequest {
                    cart_id: input.cart_id,
                    locale: input.locale.clone(),
                },
            )
            .await
            .map_err(|error| checkout_port_error("read_cart_checkout_snapshot", error))?;
        if cart.id != input.cart_id || cart.tenant_id != tenant_id {
            return Err(checkout_port_error(
                "read_cart_checkout_snapshot",
                PortError::invariant_violation(
                    "commerce.checkout_cart_mismatch",
                    "Cart owner returned a different checkout identity",
                ),
            ));
        }
        if cart.status == "completed" {
            if let Some(response) = self
                .recover_existing_checkout(tenant_id, actor_id, cart.clone())
                .await?
            {
                return Ok(response);
            }
            return Err(CheckoutError::CartNotReady(cart.id));
        }
        if cart.status == "checking_out" {
            if let Some(response) = self
                .recover_existing_checkout(tenant_id, actor_id, cart.clone())
                .await?
            {
                return Ok(response);
            }
            return Err(CheckoutError::CheckoutInProgress(input.cart_id));
        }
        if cart.status != "active" {
            return Err(CheckoutError::CartNotReady(cart.id));
        }
        if cart.line_items.is_empty() {
            return Err(CheckoutError::EmptyCart(cart.id));
        }
        // Refuse malformed/oversized input before changing the cart lifecycle. The locked
        // snapshot is checked again below, so this admission is not a concurrency fence.
        super::checkout_catalog::variant_demands(&cart)?;
        let context_input = UpdateCartContextInput {
            email: cart.email.clone(),
            region_id: cart.region_id.or(input.region_id),
            country_code: cart.country_code.clone().or(input.country_code.clone()),
            locale_code: cart.locale_code.clone().or(input.locale.clone()),
            selected_shipping_option_id: input
                .shipping_option_id
                .or(cart.selected_shipping_option_id),
            shipping_selections: input.shipping_selections.clone(),
        };
        // Atomic preparation may already have frozen this exact context. Compare only; do
        // not route it through a context writer or re-quote it during materialization/recovery.
        let context_is_current =
            cart.context_is_current(&context_input)
                .map_err(|error| match error {
                    CartError::Validation(message) => CheckoutError::Validation(message),
                    other => CheckoutError::from(other),
                })?;
        // Refuse an unbound saved Channel before any context/lifecycle write.
        // For a context change, verify the selected authority before editing
        // the Cart; the locked snapshot is still rechecked before materialization.
        if !context_is_current || self.stored_channel_admission.is_none() {
            let channel_context = checkout_product_port_context(
                tenant_id,
                actor_id,
                cart.id,
                cart.locale_code.as_deref(),
                None,
            );
            crate::storefront_channel::resolve_cart_channel_with_port(
                self.stored_channel_admission.as_deref(),
                &channel_context,
                &cart,
            )
            .await
            .map_err(|error| checkout_port_error("read_checkout_channel", error))?;
        }
        if !context_is_current {
            // The context write must not precede Tenant admission. Recheck the
            // locked Cart snapshot before order materialization as usual.
            self.context_service
                .load_tenant_default_locale(tenant_id)
                .await
                .map_err(|error| checkout_tenant_context_error("resolve_context", error))?;
            let pricing_context = rustok_cart::CartPricingContextGuard::capture(&cart)
                .map_err(|error| checkout_port_error("capture_cart_context", error))?;
            cart = self
                .cart_checkout_port
                .update_cart_checkout_context(
                    checkout_cart_port_context(
                        tenant_id,
                        actor_id,
                        cart.id,
                        cart.locale_code.as_deref().or(input.locale.as_deref()),
                        cart.channel_slug.as_deref(),
                        "update_context",
                        true,
                    ),
                    CartContextUpdateRequest {
                        cart_id: cart.id,
                        input: context_input,
                        pricing_context,
                        pricing: rustok_cart::CartContextPricing::Preserve,
                    },
                )
                .await
                .map_err(|error| checkout_port_error("update_cart_checkout_context", error))?;
        }
        let cart = self
            .cart_checkout_port
            .begin_cart_checkout(
                checkout_cart_port_context(
                    tenant_id,
                    actor_id,
                    cart.id,
                    cart.locale_code.as_deref(),
                    cart.channel_slug.as_deref(),
                    "begin",
                    true,
                ),
                CartCheckoutLifecycleRequest { cart_id: cart.id },
            )
            .await
            .map_err(|error| checkout_port_error("begin_cart_checkout", error))?;
        let public_channel_slug = match self
            .validate_cart_inventory(tenant_id, actor_id, &cart)
            .await
        {
            Ok(channel) => channel,
            Err(error) => {
                self.release_cart_checkout_or_log(tenant_id, actor_id, &cart)
                    .await;
                return Err(error);
            }
        };
        let context = match self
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
        {
            Ok(context) => context,
            Err(error) => {
                self.release_cart_checkout_or_log(tenant_id, actor_id, &cart)
                    .await;
                return Err(checkout_tenant_context_error("resolve_context", error));
            }
        };
        if let Err(error) = self
            .validate_delivery_groups(
                tenant_id,
                &cart,
                context.locale.as_str(),
                Some(context.default_locale.as_str()),
                public_channel_slug.as_deref(),
            )
            .await
        {
            self.release_cart_checkout_or_log(tenant_id, actor_id, &cart)
                .await;
            return Err(error);
        }
        let order_metadata = merge_checkout_metadata(
            input.metadata.clone(),
            checkout_cart_context_metadata(&cart, &context),
        );
        let checkout_result: CheckoutResult<CompleteCheckoutResponse> = async {
            let channel_context = checkout_product_port_context(
                tenant_id,
                actor_id,
                cart.id,
                cart.locale_code.as_deref(),
                None,
            );
            crate::storefront_channel::resolve_cart_channel_with_port(
                self.stored_channel_admission.as_deref(),
                &channel_context,
                &cart,
            )
            .await
            .map_err(|error| checkout_port_error("read_checkout_channel", error))?;
            let mut order = self
                .order_service
                .create_order_with_channel(
                    tenant_id,
                    actor_id,
                    CreateOrderInput {
                        customer_id: cart.customer_id,
                        currency_code: cart.currency_code.clone(),
                        shipping_total: cart.shipping_total,
                        line_items: cart
                            .line_items
                            .iter()
                            .map(|item| CreateOrderLineItemInput {
                                product_id: item.product_id,
                                variant_id: item.variant_id,
                                fulfillment_requirement: match item.fulfillment_requirement {
                                    rustok_cart::CartLineFulfillmentRequirement::Digital => {
                                        rustok_order::OrderLineFulfillmentRequirement::Digital
                                    }
                                    rustok_cart::CartLineFulfillmentRequirement::Physical => {
                                        rustok_order::OrderLineFulfillmentRequirement::Physical
                                    }
                                },
                                shipping_profile_slug: item.shipping_profile_slug.clone(),
                                seller_id: item.seller_id.clone(),
                                sku: item.sku.clone(),
                                title: item.title.clone(),
                                quantity: item.quantity,
                                unit_price: item.unit_price,
                                metadata: merge_checkout_metadata(
                                    item.metadata.clone(),
                                    checkout_order_line_item_metadata(item.id),
                                ),
                            })
                            .collect(),
                        adjustments: checkout_order_adjustments(&cart),
                        tax_lines: checkout_order_tax_lines(&cart),
                        metadata: order_metadata.clone(),
                    },
                    cart.channel_id,
                    cart.channel_slug.clone(),
                )
                .await
                .map_err(stage_error("create_order"))?;

            if let Err(error) = self
                .order_service
                .confirm_order(tenant_id, actor_id, order.id)
                .await
            {
                self.compensate_order(tenant_id, actor_id, order.id, "confirm_order_failed")
                    .await;
                return Err(stage_error("confirm_order")(error));
            } else {
                order = self
                    .order_service
                    .get_order_with_locale_fallback(
                        tenant_id,
                        order.id,
                        context.locale.as_str(),
                        Some(context.default_locale.as_str()),
                    )
                    .await
                    .map_err(stage_error("reload_order"))?;
            }

            let payment_collection = match self
                .payment_service
                .find_reusable_collection_by_cart(tenant_id, cart.id)
                .await
            {
                Ok(Some(existing)) => match self
                    .payment_service
                    .attach_order_to_collection(
                        tenant_id,
                        existing.id,
                        order.id,
                        input.metadata.clone(),
                    )
                    .await
                {
                    Ok(collection) => collection,
                    Err(error) => {
                        self.compensate_order(
                            tenant_id,
                            actor_id,
                            order.id,
                            "payment_collection_failed",
                        )
                        .await;
                        return Err(stage_error("attach_payment_collection")(error));
                    }
                },
                Ok(None) => match self
                    .payment_service
                    .create_collection(
                        tenant_id,
                        CreatePaymentCollectionInput {
                            cart_id: Some(cart.id),
                            order_id: Some(order.id),
                            customer_id: cart.customer_id,
                            currency_code: cart.currency_code.clone(),
                            amount: cart.total_amount,
                            metadata: input.metadata.clone(),
                        },
                    )
                    .await
                {
                    Ok(collection) => collection,
                    Err(error) => {
                        self.compensate_order(
                            tenant_id,
                            actor_id,
                            order.id,
                            "payment_collection_failed",
                        )
                        .await;
                        return Err(stage_error("create_payment_collection")(error));
                    }
                },
                Err(error) => {
                    self.compensate_order(
                        tenant_id,
                        actor_id,
                        order.id,
                        "payment_collection_failed",
                    )
                    .await;
                    return Err(stage_error("load_payment_collection")(error));
                }
            };

            let authorized_payment = match payment_collection.status.as_str() {
                "pending" => {
                    let provider_id = payment_collection
                        .provider_id
                        .clone()
                        .unwrap_or_else(|| MANUAL_PROVIDER_ID.to_string());
                    let provider_result = match self
                        .payment_provider_registry
                        .execute_authorize(
                            provider_id.as_str(),
                            PaymentProviderOperationRequest {
                                tenant_id,
                                collection_id: payment_collection.id,
                                amount: cart.total_amount,
                                currency_code: cart.currency_code.clone(),
                                idempotency_key: Some(format!(
                                    "checkout:{}:authorize:{}",
                                    cart.id, payment_collection.id
                                )),
                                metadata: input.metadata.clone(),
                            },
                        )
                        .await
                    {
                        Ok(result) => result,
                        Err(error) => {
                            self.compensate_payment_and_order(
                                tenant_id,
                                actor_id,
                                payment_collection.id,
                                order.id,
                                "payment_provider_authorization_failed",
                            )
                            .await;
                            return Err(stage_error("execute_authorize_payment_provider")(error));
                        }
                    };
                    match self
                        .payment_service
                        .authorize_collection(
                            tenant_id,
                            payment_collection.id,
                            AuthorizePaymentInput {
                                provider_id: Some(provider_result.provider_id),
                                provider_payment_id: provider_result.external_reference,
                                amount: Some(provider_result.authorized_amount),
                                metadata: provider_result.metadata,
                            },
                        )
                        .await
                    {
                        Ok(collection) => collection,
                        Err(error) => {
                            self.compensate_payment_and_order(
                                tenant_id,
                                actor_id,
                                payment_collection.id,
                                order.id,
                                "payment_authorization_failed",
                            )
                            .await;
                            return Err(stage_error("authorize_payment")(error));
                        }
                    }
                }
                "authorized" | "captured" => payment_collection.clone(),
                status => {
                    self.compensate_payment_and_order(
                        tenant_id,
                        actor_id,
                        payment_collection.id,
                        order.id,
                        "payment_authorization_failed",
                    )
                    .await;
                    return Err(stage_error("authorize_payment")(
                        PaymentError::InvalidTransition {
                            from: status.to_string(),
                            to: "authorized".to_string(),
                        },
                    ));
                }
            };

            let fulfillments = if input.create_fulfillment {
                match self
                    .create_fulfillments_for_delivery_groups(
                        tenant_id,
                        &order,
                        cart.customer_id,
                        &cart,
                        input.metadata.clone(),
                    )
                    .await
                {
                    Ok(fulfillments) => fulfillments,
                    Err(error) => {
                        self.compensate_payment_and_order(
                            tenant_id,
                            actor_id,
                            authorized_payment.id,
                            order.id,
                            "fulfillment_creation_failed",
                        )
                        .await;
                        return Err(error);
                    }
                }
            } else {
                Vec::new()
            };

            let captured_payment = match authorized_payment.status.as_str() {
                "authorized" => {
                    let provider_id = authorized_payment
                        .provider_id
                        .clone()
                        .unwrap_or_else(|| MANUAL_PROVIDER_ID.to_string());
                    let provider_result = match self
                        .payment_provider_registry
                        .execute_capture(
                            provider_id.as_str(),
                            PaymentProviderOperationRequest {
                                tenant_id,
                                collection_id: authorized_payment.id,
                                amount: cart.total_amount,
                                currency_code: cart.currency_code.clone(),
                                idempotency_key: Some(format!(
                                    "checkout:{}:capture:{}",
                                    cart.id, authorized_payment.id
                                )),
                                metadata: input.metadata.clone(),
                            },
                        )
                        .await
                    {
                        Ok(result) => result,
                        Err(error) => {
                            self.compensate_payment_and_order(
                                tenant_id,
                                actor_id,
                                authorized_payment.id,
                                order.id,
                                "payment_provider_capture_failed",
                            )
                            .await;
                            return Err(stage_error("execute_capture_payment_provider")(error));
                        }
                    };
                    match self
                        .payment_service
                        .capture_collection(
                            tenant_id,
                            authorized_payment.id,
                            rustok_payment::dto::CapturePaymentInput {
                                amount: Some(provider_result.captured_amount),
                                metadata: provider_result.metadata,
                            },
                        )
                        .await
                    {
                        Ok(collection) => collection,
                        Err(error) => {
                            self.compensate_payment_and_order(
                                tenant_id,
                                actor_id,
                                authorized_payment.id,
                                order.id,
                                "payment_capture_failed",
                            )
                            .await;
                            return Err(stage_error("capture_payment")(error));
                        }
                    }
                }
                "captured" => authorized_payment,
                status => {
                    self.compensate_payment_and_order(
                        tenant_id,
                        actor_id,
                        authorized_payment.id,
                        order.id,
                        "payment_capture_failed",
                    )
                    .await;
                    return Err(stage_error("capture_payment")(
                        PaymentError::InvalidTransition {
                            from: status.to_string(),
                            to: "captured".to_string(),
                        },
                    ));
                }
            };
            let payment_reference = captured_payment
                .payments
                .last()
                .map(|payment| payment.provider_payment_id.clone())
                .unwrap_or_else(|| format!("manual_{}", order.id));
            let payment_method = captured_payment
                .provider_id
                .clone()
                .unwrap_or_else(|| MANUAL_PROVIDER_ID.to_string());

            let order = self
                .order_service
                .mark_paid(
                    tenant_id,
                    actor_id,
                    order.id,
                    payment_reference,
                    payment_method,
                )
                .await
                .map_err(stage_error("mark_order_paid"))?;

            let cart = self
                .cart_checkout_port
                .complete_cart_checkout(
                    checkout_cart_port_context(
                        tenant_id,
                        actor_id,
                        cart.id,
                        cart.locale_code.as_deref(),
                        cart.channel_slug.as_deref(),
                        "complete",
                        true,
                    ),
                    CartCheckoutLifecycleRequest { cart_id: cart.id },
                )
                .await
                .map_err(|error| checkout_port_error("complete_cart_checkout", error))?;

            Ok(CompleteCheckoutResponse {
                cart,
                order,
                payment_collection: captured_payment,
                fulfillment: fulfillment_shim(&fulfillments),
                fulfillments,
                context,
            })
        }
        .await;

        if should_release_checkout_lock(&checkout_result) {
            self.release_cart_checkout_or_log(tenant_id, actor_id, &cart)
                .await;
        }

        checkout_result
    }

    async fn validate_cart_inventory(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        cart: &rustok_cart::dto::CartResponse,
    ) -> CheckoutResult<Option<String>> {
        let demands = super::checkout_catalog::variant_demands(cart)?;
        let channel_context = checkout_product_port_context(
            tenant_id,
            actor_id,
            cart.id,
            cart.locale_code.as_deref(),
            None,
        );
        let public_channel_slug = crate::storefront_channel::resolve_cart_channel_with_port(
            self.stored_channel_admission.as_deref(),
            &channel_context,
            cart,
        )
        .await
        .map_err(|error| checkout_port_error("read_checkout_channel", error))?;
        // Batch product reads concurrently to avoid N+1 sequential owner calls
        let product_futures = demands
            .iter()
            .map(|demand| {
                let variant_id = demand.variant_id;
                let product_id = demand.product_id;
                let locale = cart.locale_code.clone();
                let cart_locale = cart.locale_code.clone();
                let cart_id = cart.id;
                let channel_slug = public_channel_slug.clone();
                let port = self.product_catalog_read_port.clone();
                async move {
                    let ctx = checkout_product_port_context(
                        tenant_id,
                        actor_id,
                        cart_id,
                        cart_locale.as_deref(),
                        channel_slug.as_deref(),
                    );
                    let product = match product_id {
                        Some(product_id) => {
                            port.read_product_projection(
                                ctx,
                                ProductProjectionRequest {
                                    product_id,
                                    locale: locale.clone(),
                                    fallback_locale: None,
                                },
                            )
                            .await
                        }
                        None => {
                            port.read_variant_product_projection(
                                ctx,
                                VariantProductProjectionRequest {
                                    variant_id,
                                    locale: locale.clone(),
                                    fallback_locale: None,
                                },
                            )
                            .await
                        }
                    }
                    .map_err(|error| {
                        checkout_port_error("read_checkout_product_projection", error)
                    })?;
                    Ok::<_, CheckoutError>(product)
                }
            })
            .collect::<Vec<_>>();
        let products = try_join_all(product_futures).await?;
        for (demand, product) in demands.iter().zip(products.iter()) {
            for line_item in &demand.line_items {
                super::checkout_catalog::validate_variant_line(
                    tenant_id,
                    line_item,
                    product,
                    public_channel_slug.as_deref(),
                )?;
            }
        }
        // Batch inventory checks concurrently
        let inventory_futures = demands.iter().map(|demand| {
            let variant_id = demand.variant_id;
            let quantity = demand.quantity;
            let cart_id = cart.id;
            let cart_locale = cart.locale_code.clone();
            let channel_slug = public_channel_slug.clone();
            let port = self.inventory_reservation_port.clone();
            async move {
                let ctx = checkout_inventory_port_context(
                    tenant_id,
                    actor_id,
                    cart_id,
                    cart_locale.as_deref(),
                    channel_slug.as_deref(),
                );
                let availability = port
                    .check_availability(
                        ctx,
                        InventoryAvailabilityRequest {
                            variant_id,
                            requested_quantity: demand.quantity,
                            channel_slug: channel_slug.clone(),
                        },
                    )
                    .await
                    .map_err(|error| checkout_port_error("check_inventory_availability", error))?;
                super::checkout_catalog::validate_inventory_observation(
                    &availability,
                    variant_id,
                    quantity,
                )
                .map_err(|error| checkout_port_error("check_inventory_availability", error))?;
                if !availability.available {
                    return Err(CheckoutError::Validation(format!(
                        "Variant {} does not have enough available inventory for the cart channel",
                        variant_id
                    )));
                }
                Ok::<_, CheckoutError>(())
            }
        }).collect::<Vec<_>>();
        try_join_all(inventory_futures).await?;

        Ok(public_channel_slug)
    }

    async fn release_cart_checkout(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        cart: &rustok_cart::dto::CartResponse,
    ) -> Result<(), CheckoutError> {
        self.cart_checkout_port
            .release_cart_checkout(
                checkout_cart_port_context(
                    tenant_id,
                    actor_id,
                    cart.id,
                    cart.locale_code.as_deref(),
                    cart.channel_slug.as_deref(),
                    "release",
                    true,
                ),
                CartCheckoutLifecycleRequest { cart_id: cart.id },
            )
            .await
            .map(|_| ())
            .map_err(|error| checkout_port_error("release_cart_checkout", error))
    }

    /// Releases the cart checkout lock, recording the failure instead of silently dropping it.
    ///
    /// A failed release leaves the cart in `checking_out`; that state is recoverable
    /// (`recover_existing_checkout`/`begin_cart_checkout` on the next attempt), so it must not
    /// replace the original money-path error, but it must never be invisible either.
    async fn release_cart_checkout_or_log(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        cart: &rustok_cart::dto::CartResponse,
    ) {
        if let Err(error) = self.release_cart_checkout(tenant_id, actor_id, cart).await {
            tracing::error!(
                tenant_id = %tenant_id,
                cart_id = %cart.id,
                error = %error,
                "failed to release cart checkout lock; cart may remain in checking_out state"
            );
        }
    }

    async fn recover_existing_checkout(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        cart: rustok_cart::dto::CartResponse,
    ) -> CheckoutResult<Option<CompleteCheckoutResponse>> {
        let Some(payment_collection) = self
            .payment_service
            .find_latest_collection_by_cart(tenant_id, cart.id)
            .await
            .map_err(stage_error("load_payment_collection"))?
        else {
            return Ok(None);
        };
        let Some(order_id) = payment_collection.order_id else {
            return Ok(None);
        };

        let order_locale = match cart.locale_code.as_deref() {
            Some(locale) => locale.to_string(),
            None => self
                .context_service
                .load_tenant_default_locale(tenant_id)
                .await
                .map_err(|error| {
                    checkout_tenant_context_error("load_tenant_default_locale", error)
                })?,
        };
        let order = self
            .order_service
            .get_order_with_locale_fallback(tenant_id, order_id, order_locale.as_str(), None)
            .await
            .map_err(stage_error("load_order"))?;
        let is_completed_checkout =
            payment_collection.status == "captured" && order.status == "paid";
        if !is_completed_checkout {
            return Ok(None);
        }

        let cart = if cart.status == "checking_out" {
            self.cart_checkout_port
                .complete_cart_checkout(
                    checkout_cart_port_context(
                        tenant_id,
                        actor_id,
                        cart.id,
                        cart.locale_code.as_deref(),
                        cart.channel_slug.as_deref(),
                        "recover_complete",
                        true,
                    ),
                    CartCheckoutLifecycleRequest { cart_id: cart.id },
                )
                .await
                .map_err(|error| checkout_port_error("complete_recovered_cart_checkout", error))?
        } else {
            cart
        };
        let fulfillments = self
            .fulfillment_service
            .list_by_order(tenant_id, order.id)
            .await
            .map_err(stage_error("load_fulfillments"))?;
        let context = self
            .context_service
            .resolve_context(
                tenant_id,
                ResolveStoreContextInput {
                    region_id: cart.region_id,
                    country_code: cart.country_code.clone(),
                    locale: cart.locale_code.clone(),
                    currency_code: Some(cart.currency_code.clone()),
                },
            )
            .await
            .map_err(|error| checkout_tenant_context_error("resolve_context", error))?;

        Ok(Some(CompleteCheckoutResponse {
            cart,
            order,
            payment_collection,
            fulfillment: fulfillment_shim(&fulfillments),
            fulfillments,
            context,
        }))
    }

    async fn validate_delivery_groups(
        &self,
        tenant_id: Uuid,
        cart: &rustok_cart::dto::CartResponse,
        requested_locale: &str,
        tenant_default_locale: Option<&str>,
        public_channel_slug: Option<&str>,
    ) -> CheckoutResult<()> {
        for delivery_group in &cart.delivery_groups {
            let Some(selected_shipping_option_id) = delivery_group.selected_shipping_option_id
            else {
                return Err(CheckoutError::Validation(format!(
                    "Delivery group {} does not have a selected shipping option",
                    delivery_group.shipping_profile_slug
                )));
            };
            let option = self
                .fulfillment_service
                .get_shipping_option(
                    tenant_id,
                    selected_shipping_option_id,
                    Some(requested_locale),
                    tenant_default_locale,
                )
                .await
                .map_err(stage_error("load_shipping_option"))?;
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
            let required_shipping_profiles =
                BTreeSet::from([delivery_group.shipping_profile_slug.clone()]);
            if !is_shipping_option_compatible_with_profiles(&option, &required_shipping_profiles) {
                return Err(CheckoutError::Validation(format!(
                    "Shipping option {} is not compatible with delivery group {}",
                    option.id, delivery_group.shipping_profile_slug
                )));
            }
        }

        Ok(())
    }

    async fn create_fulfillments_for_delivery_groups(
        &self,
        tenant_id: Uuid,
        order: &crate::dto::OrderResponse,
        customer_id: Option<Uuid>,
        cart: &rustok_cart::dto::CartResponse,
        metadata: serde_json::Value,
    ) -> CheckoutResult<Vec<rustok_fulfillment::dto::FulfillmentResponse>> {
        let mut fulfillments = Vec::with_capacity(cart.delivery_groups.len());

        for delivery_group in &cart.delivery_groups {
            let items = fulfillment_items_for_delivery_group(order, delivery_group)?;
            let selected_shipping_option_id = delivery_group.selected_shipping_option_id;
            let group_metadata = merge_checkout_metadata(
                metadata.clone(),
                serde_json::json!({
                    "delivery_group": {
                        "shipping_profile_slug": delivery_group.shipping_profile_slug,
                        "seller_id": delivery_group.seller_id,
                        "line_item_ids": delivery_group.line_item_ids,
                    }
                }),
            );
            let fulfillment = self
                .fulfillment_service
                .create_fulfillment(
                    tenant_id,
                    CreateFulfillmentInput {
                        order_id: order.id,
                        shipping_option_id: selected_shipping_option_id,
                        customer_id,
                        carrier: None,
                        tracking_number: None,
                        items: Some(items),
                        metadata: group_metadata,
                    },
                )
                .await
                .map_err(stage_error("create_fulfillment"))?;

            fulfillments.push(fulfillment);
        }

        Ok(fulfillments)
    }

    async fn compensate_order(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        reason: &str,
    ) {
        if let Err(error) = self
            .order_service
            .cancel_order(tenant_id, actor_id, order_id, Some(reason.to_string()))
            .await
        {
            tracing::error!(
                tenant_id = %tenant_id,
                order_id = %order_id,
                reason = %reason,
                error = %error,
                "checkout compensation could not cancel the order"
            );
        }
    }

    async fn compensate_payment_and_order(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        payment_collection_id: Uuid,
        order_id: Uuid,
        reason: &str,
    ) {
        if let Err(error) = self
            .payment_service
            .cancel_collection(
                tenant_id,
                payment_collection_id,
                CancelPaymentInput {
                    reason: Some(reason.to_string()),
                    metadata: serde_json::json!({ "compensated": true }),
                },
            )
            .await
        {
            tracing::error!(
                tenant_id = %tenant_id,
                payment_collection_id = %payment_collection_id,
                reason = %reason,
                error = %error,
                "checkout compensation could not cancel the payment collection"
            );
        }
        if let Err(error) = self
            .order_service
            .cancel_order(tenant_id, actor_id, order_id, Some(reason.to_string()))
            .await
        {
            tracing::error!(
                tenant_id = %tenant_id,
                order_id = %order_id,
                reason = %reason,
                error = %error,
                "checkout compensation could not cancel the order"
            );
        }
    }
}

fn checkout_inventory_port_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    cart_id: Uuid,
    locale: Option<&str>,
    channel_slug: Option<&str>,
) -> PortContext {
    let locale = locale
        .and_then(normalize_locale_tag)
        .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
    let context = PortContext::new(
        tenant_id.to_string(),
        super::checkout_catalog::checkout_actor(actor_id),
        locale,
        format!("checkout:{cart_id}:inventory"),
    )
    .with_deadline(Duration::from_secs(2));

    match channel_slug {
        Some(channel_slug) => context.with_channel(channel_slug),
        None => context,
    }
}

fn checkout_product_port_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    cart_id: Uuid,
    locale: Option<&str>,
    channel_slug: Option<&str>,
) -> PortContext {
    let locale = locale
        .and_then(normalize_locale_tag)
        .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
    let context = PortContext::new(
        tenant_id.to_string(),
        super::checkout_catalog::checkout_actor(actor_id),
        locale,
        format!("checkout:{cart_id}:product"),
    )
    .with_deadline(Duration::from_secs(2));

    match channel_slug {
        Some(channel_slug) => context.with_channel(channel_slug),
        None => context,
    }
}

fn checkout_cart_port_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    cart_id: Uuid,
    locale: Option<&str>,
    channel_slug: Option<&str>,
    operation: &str,
    write: bool,
) -> PortContext {
    let locale = locale
        .and_then(normalize_locale_tag)
        .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
    let context = PortContext::new(
        tenant_id.to_string(),
        super::checkout_catalog::checkout_actor(actor_id),
        locale,
        format!("checkout:{cart_id}:cart:{operation}"),
    )
    .with_deadline(Duration::from_secs(2));
    let context = match channel_slug {
        Some(channel_slug) => context.with_channel(channel_slug),
        None => context,
    };

    if write {
        context.with_idempotency_key(format!("checkout:{cart_id}:cart:{operation}"))
    } else {
        context
    }
}

fn checkout_port_error(stage: &'static str, error: PortError) -> CheckoutError {
    CheckoutError::BoundaryFailure {
        stage,
        kind: error.kind,
        code: error.code,
        message: error.message,
        retryable: error.retryable,
    }
}

fn checkout_tenant_context_error(
    stage: &'static str,
    error: super::StoreContextError,
) -> CheckoutError {
    match error {
        super::StoreContextError::TenantBoundary {
            kind, retryable, ..
        } => CheckoutError::BoundaryFailure {
            stage,
            kind,
            code: "commerce.checkout_tenant_read_failed".into(),
            message: "Checkout tenant context could not be resolved".into(),
            retryable,
        },
        other => stage_error(stage)(other),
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

fn should_release_checkout_lock(result: &CheckoutResult<CompleteCheckoutResponse>) -> bool {
    match result {
        Err(CheckoutError::StageFailure { stage, .. }) => {
            !matches!(*stage, "mark_order_paid" | "complete_cart")
        }
        Err(_) => true,
        Ok(_) => false,
    }
}

fn merge_checkout_metadata(base: serde_json::Value, patch: serde_json::Value) -> serde_json::Value {
    match (base, patch) {
        (serde_json::Value::Object(mut base), serde_json::Value::Object(patch)) => {
            for (key, value) in patch {
                base.insert(key, value);
            }
            serde_json::Value::Object(base)
        }
        (_, patch) => patch,
    }
}

fn checkout_cart_context_metadata(
    cart: &rustok_cart::dto::CartResponse,
    context: &crate::dto::StoreContextResponse,
) -> serde_json::Value {
    serde_json::json!({
        "cart_context": {
            "region_id": cart.region_id,
            "country_code": cart.country_code,
            "locale": context.locale,
            "currency_code": context.currency_code,
            "selected_shipping_option_id": cart.selected_shipping_option_id,
            "email": cart.email,
        }
    })
}

fn checkout_order_line_item_metadata(cart_line_item_id: Uuid) -> serde_json::Value {
    serde_json::json!({
        "checkout": {
            "cart_line_item_id": cart_line_item_id,
        }
    })
}

fn checkout_order_adjustments(
    cart: &rustok_cart::dto::CartResponse,
) -> Vec<CreateOrderAdjustmentInput> {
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

fn checkout_order_tax_lines(cart: &rustok_cart::dto::CartResponse) -> Vec<CreateOrderTaxLineInput> {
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

fn cart_line_item_id_from_order_line_item(
    item: &crate::dto::OrderLineItemResponse,
) -> Option<Uuid> {
    item.metadata
        .get("checkout")
        .and_then(|checkout| checkout.get("cart_line_item_id"))
        .and_then(serde_json::Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
}

fn fulfillment_items_for_delivery_group(
    order: &crate::dto::OrderResponse,
    delivery_group: &rustok_cart::dto::CartDeliveryGroupResponse,
) -> CheckoutResult<Vec<crate::dto::CreateFulfillmentItemInput>> {
    let mut items = Vec::with_capacity(delivery_group.line_item_ids.len());

    for cart_line_item_id in &delivery_group.line_item_ids {
        let order_line_item = order
            .line_items
            .iter()
            .find(|item| cart_line_item_id_from_order_line_item(item) == Some(*cart_line_item_id))
            .ok_or_else(|| {
                CheckoutError::Validation(format!(
                    "order line item for cart line item {cart_line_item_id} is missing from delivery group projection"
                ))
            })?;

        items.push(crate::dto::CreateFulfillmentItemInput {
            order_line_item_id: order_line_item.id,
            quantity: order_line_item.quantity,
            metadata: serde_json::json!({
                "source_cart_line_item_id": cart_line_item_id,
                "shipping_profile_slug": delivery_group.shipping_profile_slug,
                "seller_id": delivery_group.seller_id,
            }),
        });
    }

    Ok(items)
}

fn fulfillment_shim(
    fulfillments: &[rustok_fulfillment::dto::FulfillmentResponse],
) -> Option<rustok_fulfillment::dto::FulfillmentResponse> {
    if fulfillments.len() == 1 {
        fulfillments.first().cloned()
    } else {
        None
    }
}

impl From<CartError> for CheckoutError {
    fn from(source: CartError) -> Self {
        stage_error("cart")(source)
    }
}

impl From<OrderError> for CheckoutError {
    fn from(source: OrderError) -> Self {
        stage_error("order")(source)
    }
}

impl From<PaymentError> for CheckoutError {
    fn from(source: PaymentError) -> Self {
        stage_error("payment")(source)
    }
}

impl From<FulfillmentError> for CheckoutError {
    fn from(source: FulfillmentError) -> Self {
        stage_error("fulfillment")(source)
    }
}
