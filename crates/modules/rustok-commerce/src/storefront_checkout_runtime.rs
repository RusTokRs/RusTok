use rustok_api::{
    AuthContext, OptionalAuthContext, PortActor, PortContext, RequestContext, TenantContext,
};
use rustok_cart_ports::{CartStorefrontPort, CartStorefrontReadRequest};
use rustok_channel_ports::ActiveChannelSelectionPort;
use rustok_core::events::TransactionalEventBus;
use rustok_customer_ports::CustomerReadPort;
use rustok_fulfillment_ports::ShippingOptionReadPort;
use rustok_order_ports::{
    CheckoutOrderCompensationPort, OrderReadPort, ReadOrderProjectionRequest,
};
use rustok_payment_ports::{CheckoutPaymentCompensationPort, CheckoutPaymentExecutionPort};
use rustok_payment_ports::{
    ListRefundsByOrderRequest, PaymentCartReadPort, PaymentCollectionCreateOrReuseRequest,
    PaymentCollectionPort, PaymentCollectionResponse, PaymentOrderReadPort,
    ReusablePaymentCollectionByCartRequest,
};
use rustok_pricing_ports::PricingReadPort;
use rustok_region_ports::RegionReadPort;
use sea_orm::DatabaseConnection;
use serde_json::{Value, json};
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone)]
pub struct StorefrontCheckoutRuntime {
    db: DatabaseConnection,
    cart_storefront_port: Option<Arc<dyn CartStorefrontPort>>,
    customer_read_port: Option<Arc<dyn CustomerReadPort>>,
    payment_cart_read_port: Option<Arc<dyn PaymentCartReadPort>>,
    payment_order_read_port: Option<Arc<dyn PaymentOrderReadPort>>,
    order_read_port: Option<Arc<dyn OrderReadPort>>,
    checkout_order_lifecycle: Option<rustok_order_ports::CheckoutOrderLifecycleBinding>,
    pricing_read_port: Option<Arc<dyn PricingReadPort>>,
    storefront_languages: Option<rustok_api::StorefrontLanguages>,
    region_read_port: Option<Arc<dyn RegionReadPort>>,
    checkout_inventory: Option<rustok_inventory_ports::InventoryCheckoutPorts>,
    fulfillment_execution_port:
        Option<Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>>,
    checkout_order_projection: Option<Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>>,
    checkout_order_settlement:
        Option<Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>>,
    order_compensation_port: Option<Arc<dyn CheckoutOrderCompensationPort>>,
    payment_compensation_port: Option<Arc<dyn CheckoutPaymentCompensationPort>>,
    payment_execution_port: Option<Arc<dyn CheckoutPaymentExecutionPort>>,
    payment_admission_fence: Option<crate::CheckoutPaymentAdmissionFence>,
    cart_transaction: Option<crate::CheckoutCartTransaction>,
    cart_checkout_admission: Option<Arc<dyn rustok_cart_ports::StorefrontCheckoutAdmissionPort>>,
    payment_collection_port: Option<Arc<dyn PaymentCollectionPort>>,
    stored_channel_admission: Option<Arc<dyn ActiveChannelSelectionPort>>,
    event_bus: TransactionalEventBus,
    shipping_option_read_port: Arc<dyn ShippingOptionReadPort>,
    product_catalog_read_port: Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>,
    #[cfg(feature = "marketplace-financial")]
    marketplace_financial: Option<crate::MarketplaceFinancialRuntime>,
}

impl StorefrontCheckoutRuntime {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        // Detached callers select each capability explicitly; a local DB
        // does not grant authority over the shipping catalog.
        Self::with_shipping_option_read_port(
            db,
            event_bus,
            crate::graphql_runtime::CommerceShippingOptionReadRuntime::unavailable()
                .shipping_option_read_port(),
        )
    }

    pub fn from_host_shipping_option_reader(
        host: &rustok_api::HostRuntimeContext,
        event_bus: TransactionalEventBus,
    ) -> Self {
        let runtime = Self::with_shipping_option_read_port(
            host.db_clone(),
            event_bus,
            crate::graphql_runtime::selected_shipping_option_read_from_host(host)
                .shipping_option_read_port(),
        )
        .with_product_catalog_read_port(crate::graphql_runtime::selected_product_read_from_host(
            host,
        ))
        .with_storefront_languages(crate::graphql_runtime::storefront_languages_from_host(host))
        .with_host_stored_channel_admission(Some(host))
        .with_payment_execution_port(
            crate::graphql_runtime::selected_checkout_payment_execution_from_host(host),
        )
        .with_host_payment_compensation_port(host)
        .with_payment_admission_fence(
            crate::graphql_runtime::selected_checkout_payment_admission_fence_from_host(host),
        )
        .with_cart_checkout_admission(
            crate::graphql_runtime::selected_checkout_cart_admission_from_host(host),
        )
        .with_cart_transaction(
            crate::graphql_runtime::selected_checkout_cart_transaction_from_host(host),
        )
        .with_checkout_order_lifecycle(
            crate::graphql_runtime::selected_checkout_order_lifecycle_from_host(host),
        )
        .with_checkout_order_projection(
            crate::graphql_runtime::selected_checkout_order_projection_from_host(host),
        )
        .with_checkout_order_settlement(
            crate::graphql_runtime::selected_checkout_order_settlement_from_host(host),
        )
        .with_fulfillment_execution_port(
            crate::graphql_runtime::selected_checkout_fulfillment_from_host(host),
        );
        #[cfg(feature = "marketplace-financial")]
        let runtime = runtime
            .with_marketplace_financial(host.shared_get::<crate::MarketplaceFinancialRuntime>());
        runtime
    }

    pub(crate) fn selected_shipping_option_read_port(&self) -> Arc<dyn ShippingOptionReadPort> {
        self.shipping_option_read_port.clone()
    }

    pub fn with_shipping_option_read_port(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        shipping_option_read_port: Arc<dyn ShippingOptionReadPort>,
    ) -> Self {
        Self {
            cart_storefront_port: None,
            customer_read_port: None,
            payment_cart_read_port: None,
            payment_order_read_port: None,
            order_read_port: None,
            checkout_order_lifecycle: None,
            pricing_read_port: None,
            storefront_languages: None,
            region_read_port: None,
            checkout_inventory: None,
            fulfillment_execution_port: None,
            checkout_order_settlement: None,
            checkout_order_projection: None,
            order_compensation_port: None,
            payment_compensation_port: None,
            payment_execution_port: None,
            payment_admission_fence: None,
            cart_transaction: None,
            cart_checkout_admission: None,
            payment_collection_port: None,
            stored_channel_admission: None,
            db,
            event_bus,
            shipping_option_read_port,
            product_catalog_read_port: None,
            #[cfg(feature = "marketplace-financial")]
            marketplace_financial: None,
        }
    }

    #[cfg(feature = "marketplace-financial")]
    pub fn with_marketplace_financial(
        mut self,
        runtime: Option<crate::MarketplaceFinancialRuntime>,
    ) -> Self {
        self.marketplace_financial = runtime;
        self
    }

    #[cfg(feature = "marketplace-financial")]
    pub(crate) fn selected_marketplace_financial(
        &self,
    ) -> Option<&crate::MarketplaceFinancialRuntime> {
        self.marketplace_financial.as_ref()
    }

    pub fn with_checkout_order_lifecycle(
        mut self,
        binding: Option<rustok_order_ports::CheckoutOrderLifecycleBinding>,
    ) -> Self {
        self.checkout_order_lifecycle = binding;
        self
    }

    pub(crate) fn selected_checkout_order_lifecycle(
        &self,
    ) -> Option<rustok_order_ports::CheckoutOrderLifecycleBinding> {
        self.checkout_order_lifecycle.clone()
    }

    pub fn with_product_catalog_read_port(
        mut self,
        port: Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>,
    ) -> Self {
        self.product_catalog_read_port = port;
        self
    }

    pub(crate) fn selected_product_catalog_read_port(
        &self,
    ) -> Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>> {
        self.product_catalog_read_port.clone()
    }

    /// Cart-dependent storefront operations use the host selection. Order refunds
    /// do not require Cart and missing Cart never falls back to a local adapter.
    pub fn with_host_cart_storefront_port(mut self, host: &rustok_api::HostRuntimeContext) -> Self {
        self.cart_storefront_port =
            crate::graphql_runtime::selected_cart_storefront_from_host(host);
        self
    }

    fn cart_storefront_port(
        &self,
    ) -> Result<&dyn CartStorefrontPort, StorefrontCheckoutRuntimeError> {
        self.cart_storefront_port.as_deref().ok_or_else(|| {
            port_runtime_error(rustok_api::PortError::unavailable(
                "commerce.storefront_cart_provider_missing",
                "Storefront Cart provider is unavailable",
            ))
        })
    }

    /// Authenticated checkout uses the Customer binding chosen by the host.
    pub fn with_host_customer_read_port(self, host: &rustok_api::HostRuntimeContext) -> Self {
        self.with_customer_read_port(host.shared_get::<Arc<dyn CustomerReadPort>>())
    }

    pub(crate) fn with_customer_read_port(
        mut self,
        port: Option<Arc<dyn CustomerReadPort>>,
    ) -> Self {
        self.customer_read_port = port;
        self
    }

    pub(crate) fn customer_read_port(&self) -> Option<&dyn CustomerReadPort> {
        self.customer_read_port.as_deref()
    }

    /// Payment collection and refund reads use the same host-owned ports as REST and GraphQL.
    pub fn with_host_payment_ports(mut self, host: &rustok_api::HostRuntimeContext) -> Self {
        self.payment_cart_read_port =
            crate::graphql_runtime::selected_payment_cart_read_from_host(host)
                .and_then(|runtime| runtime.selected_read_port());
        self.payment_order_read_port =
            crate::graphql_runtime::selected_payment_order_read_from_host(host)
                .and_then(|runtime| runtime.selected_read_port());
        self.payment_collection_port =
            crate::graphql_runtime::selected_payment_collection_from_host(host)
                .and_then(|runtime| runtime.selected_port());
        self
    }

    /// Repricing uses the host selection and never constructs a Pricing adapter here.
    pub fn with_host_pricing_read_port(self, host: &rustok_api::HostRuntimeContext) -> Self {
        self.with_pricing_read_port(
            host.shared_get::<Option<Arc<dyn PricingReadPort>>>()
                .unwrap_or_else(|| host.shared_get::<Arc<dyn PricingReadPort>>()),
        )
    }

    pub(crate) fn with_pricing_read_port(
        mut self,
        pricing: Option<Arc<dyn PricingReadPort>>,
    ) -> Self {
        self.pricing_read_port = pricing;
        self
    }

    pub(crate) fn selected_pricing_read_port(&self) -> Option<Arc<dyn PricingReadPort>> {
        self.pricing_read_port.clone()
    }

    fn pricing_read_port(&self) -> Result<&dyn PricingReadPort, StorefrontCheckoutRuntimeError> {
        self.pricing_read_port.as_deref().ok_or_else(|| {
            port_runtime_error(rustok_api::PortError::unavailable(
                "commerce.storefront_pricing_provider_missing",
                "Storefront Pricing provider is unavailable",
            ))
        })
    }

    /// Payment metadata uses the selected Region only for a fresh scoped collection.
    pub fn with_host_region_read_port(self, host: &rustok_api::HostRuntimeContext) -> Self {
        self.with_region_read_port(crate::graphql_runtime::selected_region_read_from_host(host))
    }

    pub(crate) fn with_region_read_port(mut self, port: Option<Arc<dyn RegionReadPort>>) -> Self {
        self.region_read_port = port;
        self
    }

    pub fn with_checkout_order_projection(
        mut self,
        port: Option<Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>>,
    ) -> Self {
        self.checkout_order_projection = port;
        self
    }

    pub(crate) fn selected_checkout_order_projection(
        &self,
    ) -> Option<Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>> {
        self.checkout_order_projection.clone()
    }

    pub fn with_checkout_order_settlement(
        mut self,
        port: Option<Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>>,
    ) -> Self {
        self.checkout_order_settlement = port;
        self
    }

    pub(crate) fn selected_checkout_order_settlement(
        &self,
    ) -> Option<Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>> {
        self.checkout_order_settlement.clone()
    }

    pub fn with_fulfillment_execution_port(
        mut self,
        port: Option<Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>>,
    ) -> Self {
        self.fulfillment_execution_port = port;
        self
    }

    pub(crate) fn selected_fulfillment_execution_port(
        &self,
    ) -> Option<Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>> {
        self.fulfillment_execution_port.clone()
    }

    pub fn with_host_checkout_inventory(self, host: &rustok_api::HostRuntimeContext) -> Self {
        self.with_checkout_inventory(
            crate::graphql_runtime::selected_checkout_inventory_from_host(host),
        )
    }

    pub(crate) fn with_checkout_inventory(
        mut self,
        inventory: Option<rustok_inventory_ports::InventoryCheckoutPorts>,
    ) -> Self {
        self.checkout_inventory = inventory;
        self
    }

    pub(crate) fn selected_checkout_inventory(
        &self,
    ) -> Option<&rustok_inventory_ports::InventoryCheckoutPorts> {
        self.checkout_inventory.as_ref()
    }

    /// Checkout recovery uses the host-selected Order command, not a local write adapter.
    pub fn with_host_order_compensation_port(self, host: &rustok_api::HostRuntimeContext) -> Self {
        self.with_order_compensation_port(
            crate::graphql_runtime::selected_order_compensation_from_host(host),
        )
    }

    pub(crate) fn with_order_compensation_port(
        mut self,
        port: Option<Arc<dyn CheckoutOrderCompensationPort>>,
    ) -> Self {
        self.order_compensation_port = port;
        self
    }

    pub(crate) fn selected_order_compensation_port(
        &self,
    ) -> Option<Arc<dyn CheckoutOrderCompensationPort>> {
        self.order_compensation_port.clone()
    }

    pub fn with_host_payment_compensation_port(
        self,
        host: &rustok_api::HostRuntimeContext,
    ) -> Self {
        self.with_payment_compensation_port(
            crate::graphql_runtime::selected_checkout_payment_compensation_from_host(host),
        )
    }

    pub fn with_cart_checkout_admission(
        mut self,
        admission: Option<Arc<dyn rustok_cart_ports::StorefrontCheckoutAdmissionPort>>,
    ) -> Self {
        self.cart_checkout_admission = admission;
        self
    }

    pub(crate) fn selected_cart_checkout_admission(
        &self,
    ) -> Option<Arc<dyn rustok_cart_ports::StorefrontCheckoutAdmissionPort>> {
        self.cart_checkout_admission.clone()
    }

    pub fn with_cart_transaction(mut self, port: Option<crate::CheckoutCartTransaction>) -> Self {
        self.cart_transaction = port;
        self
    }

    pub(crate) fn selected_cart_transaction(&self) -> Option<crate::CheckoutCartTransaction> {
        self.cart_transaction.clone()
    }

    pub fn with_payment_admission_fence(
        mut self,
        fence: Option<crate::CheckoutPaymentAdmissionFence>,
    ) -> Self {
        self.payment_admission_fence = fence;
        self
    }
    pub(crate) fn selected_payment_admission_fence(
        &self,
    ) -> Option<crate::CheckoutPaymentAdmissionFence> {
        self.payment_admission_fence.clone()
    }

    pub fn with_payment_execution_port(
        mut self,
        port: Option<Arc<dyn CheckoutPaymentExecutionPort>>,
    ) -> Self {
        self.payment_execution_port = port;
        self
    }
    pub(crate) fn selected_payment_execution_port(
        &self,
    ) -> Option<Arc<dyn CheckoutPaymentExecutionPort>> {
        self.payment_execution_port.clone()
    }

    pub(crate) fn with_payment_compensation_port(
        mut self,
        port: Option<Arc<dyn CheckoutPaymentCompensationPort>>,
    ) -> Self {
        self.payment_compensation_port = port;
        self
    }

    pub(crate) fn selected_payment_compensation_port(
        &self,
    ) -> Option<Arc<dyn CheckoutPaymentCompensationPort>> {
        self.payment_compensation_port.clone()
    }

    pub(crate) fn selected_storefront_languages(&self) -> Option<rustok_api::StorefrontLanguages> {
        self.storefront_languages.clone()
    }

    pub fn with_host_storefront_languages(self, host: &rustok_api::HostRuntimeContext) -> Self {
        self.with_storefront_languages(crate::graphql_runtime::storefront_languages_from_host(host))
    }

    pub fn with_storefront_languages(
        mut self,
        languages: Option<rustok_api::StorefrontLanguages>,
    ) -> Self {
        self.storefront_languages = languages;
        self
    }

    pub(crate) fn selected_region_read_port(&self) -> Option<Arc<dyn RegionReadPort>> {
        self.region_read_port.clone()
    }

    pub fn with_host_order_read_port(mut self, host: &rustok_api::HostRuntimeContext) -> Self {
        self.order_read_port = host
            .shared_get::<crate::graphql_runtime::CommerceOrderReadRuntime>()
            .map(|runtime| runtime.order_read_port());
        self
    }

    fn payment_cart_read_port(
        &self,
    ) -> Result<&dyn PaymentCartReadPort, StorefrontCheckoutRuntimeError> {
        self.payment_cart_read_port.as_deref().ok_or_else(|| {
            port_runtime_error(rustok_api::PortError::unavailable(
                "commerce.storefront_payment_read_provider_missing",
                "Storefront Payment read provider is unavailable",
            ))
        })
    }

    fn payment_collection_port(
        &self,
    ) -> Result<&dyn PaymentCollectionPort, StorefrontCheckoutRuntimeError> {
        self.payment_collection_port.as_deref().ok_or_else(|| {
            port_runtime_error(rustok_api::PortError::unavailable(
                "commerce.storefront_payment_command_provider_missing",
                "Storefront Payment command provider is unavailable",
            ))
        })
    }

    /// Mounted callers use the host's selection, including an absent provider.
    pub fn with_host_stored_channel_admission(
        self,
        host: Option<&rustok_api::HostRuntimeContext>,
    ) -> Self {
        self.with_stored_channel_admission(
            host.and_then(crate::storefront_channel::selected_channel_admission_from_host),
        )
    }

    pub fn with_stored_channel_admission(
        mut self,
        owner: Option<Arc<dyn ActiveChannelSelectionPort>>,
    ) -> Self {
        self.stored_channel_admission = owner;
        self
    }

    pub(crate) fn stored_channel_admission(&self) -> Option<Arc<dyn ActiveChannelSelectionPort>> {
        self.stored_channel_admission.clone()
    }

    pub fn db(&self) -> &DatabaseConnection {
        &self.db
    }

    pub fn db_clone(&self) -> DatabaseConnection {
        self.db.clone()
    }

    pub fn event_bus(&self) -> TransactionalEventBus {
        self.event_bus.clone()
    }

    fn shipping_option_read_port(&self) -> &dyn ShippingOptionReadPort {
        self.shipping_option_read_port.as_ref()
    }
}

#[derive(Clone, Debug)]
pub struct StorefrontPaymentCollectionCommand {
    pub cart_id: Uuid,
    pub metadata: Value,
}

#[derive(Clone, Debug)]
pub struct StorefrontShippingSelectionUpdateInput {
    pub shipping_profile_slug: String,
    pub seller_id: Option<String>,
    pub selected_shipping_option_id: Option<Uuid>,
}

#[derive(Clone, Debug)]
pub struct StorefrontShippingSelectionCommand {
    pub cart_id: Uuid,
    pub delivery_country: Option<String>,
    pub shipping_selections: Vec<StorefrontShippingSelectionUpdateInput>,
}

#[derive(Clone, Debug)]
pub struct StorefrontCheckoutCompletionCommand {
    pub cart_id: Uuid,
    pub create_fulfillment: bool,
    pub metadata: Value,
}

#[derive(Debug, Error)]
#[error("{message}")]
pub struct StorefrontCheckoutRuntimeError {
    message: String,
    owner_retryable: Option<bool>,
}

impl StorefrontCheckoutRuntimeError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            owner_retryable: None,
        }
    }

    pub(super) fn from_port_error(error: rustok_api::PortError) -> Self {
        Self {
            message: format!("{error:?}"),
            owner_retryable: Some(error.retryable),
        }
    }

    pub(super) fn owner_retryable(&self) -> Option<bool> {
        self.owner_retryable
    }
}

pub async fn read_storefront_payment_collection(
    runtime: &StorefrontCheckoutRuntime,
    tenant: &TenantContext,
    request_context: &RequestContext,
    auth: OptionalAuthContext,
    cart_id: Uuid,
) -> Result<Option<rustok_payment_ports::PaymentCollectionResponse>, StorefrontCheckoutRuntimeError>
{
    let cart_storefront_port = runtime.cart_storefront_port()?;
    let payment = runtime.payment_cart_read_port()?;
    ensure_payment_request_scope(tenant.id, request_context, auth.0.as_ref())?;
    let cart = read_storefront_cart(
        cart_storefront_port,
        storefront_cart_storefront_port_context(
            tenant.id,
            cart_id,
            Some(request_context),
            "read",
            false,
        ),
        tenant.id,
        cart_id,
    )
    .await?;
    let storefront_customer_id =
        resolve_storefront_customer_id(runtime, tenant.id, request_context, auth.0.as_ref())
            .await?;
    ensure_storefront_cart_access(&cart, storefront_customer_id)?;

    read_reusable_payment_collection(payment, &cart, request_context, auth.0.as_ref()).await
}

pub async fn read_storefront_order_refunds(
    runtime: &StorefrontCheckoutRuntime,
    tenant: &TenantContext,
    request_context: &RequestContext,
    auth: OptionalAuthContext,
    order_id: Uuid,
) -> Result<(Vec<rustok_payment_ports::RefundResponse>, u64), StorefrontCheckoutRuntimeError> {
    let auth = auth.0.ok_or_else(|| {
        StorefrontCheckoutRuntimeError::new("Authentication required to access order refunds")
    })?;
    ensure_payment_request_scope(tenant.id, request_context, Some(&auth))?;
    let order_read_port = runtime.order_read_port.as_deref().ok_or_else(|| {
        port_runtime_error(rustok_api::PortError::unavailable(
            "commerce.storefront_order_read_provider_missing",
            "Storefront Order read provider is unavailable",
        ))
    })?;
    let actor_context = PortContext::new(
        tenant.id.to_string(),
        PortActor::user(auth.user_id.to_string()),
        request_context.locale.as_str(),
        request_context.correlation_id.clone(),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    let context = match request_context.channel_slug.as_deref() {
        Some(channel) => actor_context.with_channel(channel),
        None => actor_context,
    };
    let customer = crate::storefront_customer::read_authenticated_customer(
        runtime.customer_read_port(),
        context.clone(),
        tenant.id,
        &auth,
    )
    .await
    .map_err(port_runtime_error)?;
    let order = match order_read_port
        .read_order_projection(
            context.clone(),
            ReadOrderProjectionRequest {
                order_id,
                tenant_default_locale: Some(tenant.default_locale.clone()),
            },
        )
        .await
    {
        Ok(order) => order,
        Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => {
            return Ok((Vec::new(), 0));
        }
        Err(error) => return Err(port_runtime_error(error)),
    };
    if order.id != order_id || order.tenant_id != tenant.id {
        return Err(port_runtime_error(
            rustok_api::PortError::invariant_violation(
                "commerce.storefront_order_identity_mismatch",
                "Order provider returned an inconsistent identity",
            ),
        ));
    }
    if customer.id.is_nil()
        || customer.tenant_id != tenant.id
        || customer.user_id != Some(auth.user_id)
        || order.customer_id != Some(customer.id)
    {
        return Err(port_runtime_error(rustok_api::PortError::forbidden(
            "commerce.storefront_refund_order_access_denied",
            "Order does not belong to the current storefront customer",
        )));
    }

    let payment_order_read_port = runtime.payment_order_read_port.as_deref().ok_or_else(|| {
        port_runtime_error(rustok_api::PortError::unavailable(
            "commerce.storefront_payment_order_read_provider_missing",
            "Storefront Payment order read provider is unavailable",
        ))
    })?;
    let request = ListRefundsByOrderRequest {
        order_id,
        page: 1,
        per_page: 50,
        status: None,
    };
    let page = payment_order_read_port
        .list_refunds_by_order(context, request.clone())
        .await
        .map_err(port_runtime_error)?;
    rustok_payment_ports::validate_payment_order_refund_page(tenant.id, &request, &page)
        .map_err(port_runtime_error)?;
    Ok((page.items, page.total))
}

pub async fn create_storefront_payment_collection(
    runtime: &StorefrontCheckoutRuntime,
    tenant: &TenantContext,
    request_context: &RequestContext,
    auth: OptionalAuthContext,
    command: StorefrontPaymentCollectionCommand,
) -> Result<rustok_payment_ports::PaymentCollectionResponse, StorefrontCheckoutRuntimeError> {
    let cart_storefront_port = runtime.cart_storefront_port()?;
    let payment_read = runtime.payment_cart_read_port()?;
    let payment_command = runtime.payment_collection_port()?;
    ensure_payment_request_scope(tenant.id, request_context, auth.0.as_ref())?;
    let cart = read_storefront_cart(
        cart_storefront_port,
        storefront_cart_storefront_port_context(
            tenant.id,
            command.cart_id,
            Some(request_context),
            "read",
            false,
        ),
        tenant.id,
        command.cart_id,
    )
    .await?;
    let auth_context = auth.0.clone();
    let storefront_customer_id =
        resolve_storefront_customer_id(runtime, tenant.id, request_context, auth.0.as_ref())
            .await?;
    ensure_storefront_cart_access(&cart, storefront_customer_id)?;
    let mut pricing_context = storefront_cart_storefront_port_context(
        tenant.id,
        cart.id,
        Some(request_context),
        "reprice",
        true,
    );
    if let Some(auth) = &auth_context {
        pricing_context.actor = PortActor::user(auth.user_id.to_string());
        pricing_context.claims = auth
            .scopes
            .iter()
            .cloned()
            .chain(auth.permissions.iter().map(ToString::to_string))
            .collect();
    }
    let input = rustok_cart_ports::UpdateCartContextInput {
        email: cart.email.clone(),
        region_id: cart.region_id,
        country_code: cart.country_code.clone(),
        locale_code: cart.locale_code.clone(),
        selected_shipping_option_id: cart.selected_shipping_option_id,
        shipping_selections: None,
    };
    let pricing = runtime.pricing_read_port()?;
    let cart_update =
        crate::prepare_storefront_cart_context(pricing, pricing_context.clone(), &cart, input)
            .await
            .map_err(port_runtime_error)?;
    let cart = cart_storefront_port
        .update_storefront_context(pricing_context, cart_update)
        .await
        .map_err(port_runtime_error)?;
    ensure_storefront_cart_identity(&cart, tenant.id, command.cart_id)?;

    ensure_storefront_cart_access(&cart, storefront_customer_id)?;
    if let Some(existing) = read_reusable_payment_collection(
        payment_read,
        &cart,
        request_context,
        auth_context.as_ref(),
    )
    .await?
    {
        return Ok(existing);
    }

    let context = crate::StoreContextService::with_selected_ports(
        runtime.storefront_languages.clone(),
        runtime.region_read_port.clone(),
    )
    .resolve_context(
        tenant.id,
        crate::dto::ResolveStoreContextInput {
            region_id: cart.region_id,
            country_code: cart.country_code.clone(),
            locale: Some(resolve_requested_locale(
                cart.locale_code.clone(),
                Some(request_context.locale.as_str()),
                tenant.default_locale.as_str(),
            )),
            currency_code: Some(cart.currency_code.clone()),
        },
    )
    .await
    .map_err(runtime_error)?;

    let collection = payment_command
        .create_or_reuse_collection(
            payment_port_context(&cart, request_context, auth_context.as_ref(), true),
            PaymentCollectionCreateOrReuseRequest {
                cart_id: Some(cart.id),
                order_id: None,
                customer_id: cart.customer_id,
                currency_code: cart.currency_code.clone(),
                amount: cart.total_amount,
                metadata: merge_metadata(command.metadata, cart_context_metadata(&cart, &context)),
            },
        )
        .await
        .map_err(port_runtime_error)?;
    validate_payment_collection(&cart, collection)
}

pub async fn select_storefront_shipping_option(
    runtime: &StorefrontCheckoutRuntime,
    host: &rustok_api::HostRuntimeContext,
    tenant: &TenantContext,
    request_context: Option<&RequestContext>,
    auth: OptionalAuthContext,
    command: StorefrontShippingSelectionCommand,
) -> Result<(), StorefrontCheckoutRuntimeError> {
    let request = request_context.ok_or_else(|| {
        StorefrontCheckoutRuntimeError::new(
            "Shipping changes require the admitted storefront request",
        )
    })?;
    if tenant.id.is_nil()
        || request.tenant_id != tenant.id
        || auth
            .0
            .as_ref()
            .is_some_and(|auth| auth.tenant_id != tenant.id || auth.user_id.is_nil())
        || request
            .user_id
            .is_some_and(|id| auth.0.as_ref().map(|auth| auth.user_id) != Some(id))
    {
        return Err(StorefrontCheckoutRuntimeError::new(
            "Shipping request context is unavailable",
        ));
    }
    crate::admit_storefront_buyer_request(Some(host), tenant.id, request)
        .await
        .map_err(port_runtime_error)?;
    let mut context = storefront_cart_storefront_port_context(
        tenant.id,
        command.cart_id,
        Some(request),
        "update-context",
        true,
    );
    if let Some(auth) = &auth.0 {
        context.actor = PortActor::user(auth.user_id.to_string());
        context.claims = auth
            .scopes
            .iter()
            .cloned()
            .chain(auth.permissions.iter().map(ToString::to_string))
            .collect();
    }
    let cart_storefront_port = runtime.cart_storefront_port()?;
    let cart = read_storefront_cart(
        cart_storefront_port,
        context.clone(),
        tenant.id,
        command.cart_id,
    )
    .await?;
    let storefront_customer_id =
        resolve_storefront_customer_id(runtime, tenant.id, request, auth.0.as_ref()).await?;
    ensure_storefront_cart_access(&cart, storefront_customer_id)?;
    let country_changed = command.delivery_country.is_some();
    let (region_id, country_code, locale_code, supplied_rates) =
        if let Some(country) = command.delivery_country {
            let country = country.trim().to_ascii_uppercase();
            if country.len() != 2 || !country.bytes().all(|byte| byte.is_ascii_uppercase()) {
                return Err(StorefrontCheckoutRuntimeError::new(
                    "Invalid delivery country",
                ));
            }
            let region =
                crate::graphql_runtime::selected_region_read_from_host(host).ok_or_else(|| {
                    port_runtime_error(rustok_api::PortError::unavailable(
                        "commerce.storefront_region_provider_missing",
                        "Storefront Region provider is unavailable",
                    ))
                })?;
            let storefront = crate::StoreContextService::with_selected_ports(
                runtime.storefront_languages.clone(),
                Some(region),
            )
            .resolve_context(
                tenant.id,
                crate::dto::ResolveStoreContextInput {
                    region_id: None,
                    country_code: Some(country.clone()),
                    locale: cart
                        .locale_code
                        .clone()
                        .or_else(|| Some(request.locale.clone())),
                    currency_code: Some(cart.currency_code.clone()),
                },
            )
            .await
            .map_err(|_| {
                StorefrontCheckoutRuntimeError::new("Delivery country could not be applied")
            })?;
            (
                storefront.region.map(|region| region.id),
                Some(country),
                Some(storefront.locale),
                Vec::new(),
            )
        } else {
            (
                cart.region_id,
                cart.country_code.clone(),
                cart.locale_code.clone(),
                command.shipping_selections,
            )
        };
    let shipping_selections = supplied_rates
        .into_iter()
        .map(|selection| rustok_cart_ports::CartShippingSelectionInput {
            shipping_profile_slug: selection.shipping_profile_slug,
            seller_id: selection.seller_id,
            seller_scope: None,
            selected_shipping_option_id: selection.selected_shipping_option_id,
        })
        .collect::<Vec<_>>();
    let input = rustok_cart_ports::UpdateCartContextInput {
        email: cart.email.clone(),
        region_id,
        country_code,
        locale_code,
        selected_shipping_option_id: None,
        shipping_selections: Some(shipping_selections),
    };
    let target = cart
        .project_context(&input)
        .map_err(|_| StorefrontCheckoutRuntimeError::new("Shipping context is invalid"))?;
    let public_channel_slug = crate::storefront_channel::resolve_cart_channel_with_port(
        runtime.stored_channel_admission.as_deref(),
        &context,
        &target,
    )
    .await
    .map_err(port_runtime_error)?;
    for selection in input.shipping_selections.iter().flatten() {
        if selection.selected_shipping_option_id.is_none() {
            continue;
        }
        crate::storefront_shipping::validate_storefront_shipping_option_selection(
            &target,
            selection,
            target.currency_code.as_str(),
            public_channel_slug.as_deref(),
            target
                .locale_code
                .as_deref()
                .or(Some(request.locale.as_str())),
            Some(tenant.default_locale.as_str()),
            context.clone(),
            runtime.shipping_option_read_port(),
        )
        .await
        .map_err(|_| {
            StorefrontCheckoutRuntimeError::new("storefront shipping selection validation failed")
        })?;
    }
    let pricing = runtime.pricing_read_port()?;
    let expected_country = input.country_code.clone();
    let command = crate::prepare_storefront_cart_context(pricing, context.clone(), &cart, input)
        .await
        .map_err(port_runtime_error)?;
    let updated = cart_storefront_port
        .update_storefront_context(context, command)
        .await
        .map_err(port_runtime_error)?;
    ensure_storefront_cart_identity(&updated, cart.tenant_id, cart.id)?;
    if country_changed && updated.country_code != expected_country {
        return Err(StorefrontCheckoutRuntimeError::new(
            "Delivery context is unconfirmed",
        ));
    }
    Ok(())
}

async fn resolve_storefront_customer_id(
    runtime: &StorefrontCheckoutRuntime,
    tenant_id: Uuid,
    request: &RequestContext,
    auth: Option<&AuthContext>,
) -> Result<Option<Uuid>, StorefrontCheckoutRuntimeError> {
    let Some(auth) = auth else {
        return Ok(None);
    };
    let context =
        crate::storefront_customer::authenticated_customer_context(tenant_id, request, auth);
    match crate::storefront_customer::read_authenticated_customer(
        runtime.customer_read_port(),
        context,
        tenant_id,
        auth,
    )
    .await
    {
        Ok(customer) => Ok(Some(customer.id)),
        Err(error) if crate::storefront_customer::customer_identity_missing(&error) => Ok(None),
        Err(error) => Err(port_runtime_error(error)),
    }
}

fn ensure_payment_request_scope(
    tenant_id: Uuid,
    request: &RequestContext,
    auth: Option<&AuthContext>,
) -> Result<(), StorefrontCheckoutRuntimeError> {
    if tenant_id.is_nil()
        || request.tenant_id != tenant_id
        || auth.is_some_and(|auth| auth.user_id.is_nil() || auth.tenant_id != tenant_id)
        || request
            .user_id
            .is_some_and(|id| Some(id) != auth.map(|auth| auth.user_id))
    {
        return Err(port_runtime_error(rustok_api::PortError::forbidden(
            "commerce.storefront_payment_context_mismatch",
            "Payment request context does not match the active tenant and actor",
        )));
    }
    Ok(())
}

fn payment_port_context(
    cart: &rustok_cart_ports::CartResponse,
    request: &RequestContext,
    auth: Option<&AuthContext>,
    is_write: bool,
) -> PortContext {
    let actor = auth
        .map(|auth| PortActor::user(auth.user_id.to_string()))
        .unwrap_or_else(|| PortActor::service("rustok-commerce.storefront-payment-collection"));
    let locale = resolve_requested_locale(
        cart.locale_code.clone(),
        Some(request.locale.as_str()),
        rustok_api::PLATFORM_FALLBACK_LOCALE,
    );
    let mut context = PortContext::new(
        cart.tenant_id.to_string(),
        actor,
        locale,
        request.correlation_id.clone(),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    if let Some(channel) = cart.channel_slug.as_deref() {
        context = context.with_channel(channel);
    }
    if is_write {
        context.with_idempotency_key(format!("storefront-payment-collection:{}", cart.id))
    } else {
        context
    }
}

async fn read_reusable_payment_collection(
    port: &dyn PaymentCartReadPort,
    cart: &rustok_cart_ports::CartResponse,
    request: &RequestContext,
    auth: Option<&AuthContext>,
) -> Result<Option<PaymentCollectionResponse>, StorefrontCheckoutRuntimeError> {
    let collection = port
        .find_reusable_collection_by_cart(
            payment_port_context(cart, request, auth, false),
            ReusablePaymentCollectionByCartRequest { cart_id: cart.id },
        )
        .await
        .map_err(port_runtime_error)?;
    super::validate_storefront_reusable_payment_collection(
        cart.tenant_id,
        cart.id,
        cart.customer_id,
        &collection,
    )
    .map_err(port_runtime_error)?;
    Ok(collection)
}

fn validate_payment_collection(
    cart: &rustok_cart_ports::CartResponse,
    collection: PaymentCollectionResponse,
) -> Result<PaymentCollectionResponse, StorefrontCheckoutRuntimeError> {
    if collection.id.is_nil()
        || collection.tenant_id != cart.tenant_id
        || collection.cart_id != Some(cart.id)
        || collection.customer_id != cart.customer_id
    {
        return Err(port_runtime_error(
            rustok_api::PortError::invariant_violation(
                "commerce.storefront_payment_collection_identity_mismatch",
                "Payment provider returned a collection outside the admitted Cart scope",
            ),
        ));
    }
    Ok(collection)
}

fn storefront_cart_storefront_port_context(
    tenant_id: Uuid,
    cart_id: Uuid,
    request_context: Option<&RequestContext>,
    operation: &str,
    is_write: bool,
) -> PortContext {
    let operation_key = format!("storefront-cart:{operation}:{cart_id}");
    let correlation_id = request_context
        .map(|context| context.correlation_id.clone())
        .unwrap_or_else(|| operation_key.clone());
    let locale = request_context
        .map(|context| context.locale.as_str())
        .unwrap_or(rustok_api::PLATFORM_FALLBACK_LOCALE);
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("rustok-commerce.storefront"),
        locale,
        correlation_id.clone(),
    )
    .with_causation_id(operation_key.clone())
    .with_deadline(std::time::Duration::from_secs(2));
    let context = request_context
        .and_then(|request| request.channel_slug.as_deref())
        .map(|channel| context.clone().with_channel(channel))
        .unwrap_or(context);
    if is_write {
        context.with_idempotency_key(operation_key)
    } else {
        context
    }
}

async fn read_storefront_cart(
    port: &dyn CartStorefrontPort,
    context: PortContext,
    tenant_id: Uuid,
    cart_id: Uuid,
) -> Result<rustok_cart_ports::CartResponse, StorefrontCheckoutRuntimeError> {
    let cart = port
        .read_storefront_cart(context, CartStorefrontReadRequest { cart_id })
        .await
        .map_err(port_runtime_error)?;
    ensure_storefront_cart_identity(&cart, tenant_id, cart_id)?;
    Ok(cart)
}

fn ensure_storefront_cart_identity(
    cart: &rustok_cart_ports::CartResponse,
    tenant_id: Uuid,
    cart_id: Uuid,
) -> Result<(), StorefrontCheckoutRuntimeError> {
    if cart.id != cart_id || cart.tenant_id != tenant_id {
        return Err(port_runtime_error(
            rustok_api::PortError::invariant_violation(
                "commerce.storefront_cart_identity_mismatch",
                "Cart provider returned an inconsistent identity",
            ),
        ));
    }
    Ok(())
}

fn ensure_storefront_cart_access(
    cart: &rustok_cart_ports::CartResponse,
    storefront_customer_id: Option<Uuid>,
) -> Result<(), StorefrontCheckoutRuntimeError> {
    if let Some(owner_customer_id) = cart.customer_id {
        match storefront_customer_id {
            Some(customer_id) if customer_id == owner_customer_id => Ok(()),
            Some(_) => Err(StorefrontCheckoutRuntimeError::new(
                "Cart does not belong to the current storefront customer",
            )),
            None => Err(StorefrontCheckoutRuntimeError::new(
                "Authentication required to access this cart",
            )),
        }
    } else {
        Ok(())
    }
}

fn merge_metadata(current: Value, patch: Value) -> Value {
    match (current, patch) {
        (Value::Object(mut current), Value::Object(patch)) => {
            for (key, value) in patch {
                current.insert(key, value);
            }
            Value::Object(current)
        }
        (_, patch) => patch,
    }
}

fn cart_context_metadata(
    cart: &rustok_cart_ports::CartResponse,
    context: &crate::dto::StoreContextResponse,
) -> Value {
    json!({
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

fn resolve_requested_locale(
    requested: Option<String>,
    request_context_locale: Option<&str>,
    tenant_default_locale: &str,
) -> String {
    normalize_optional(requested)
        .or_else(|| {
            request_context_locale.and_then(|value| normalize_optional(Some(value.to_string())))
        })
        .or_else(|| normalize_optional(Some(tenant_default_locale.to_string())))
        .unwrap_or_default()
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn runtime_error(error: impl std::fmt::Debug) -> StorefrontCheckoutRuntimeError {
    StorefrontCheckoutRuntimeError::new(format!("{error:?}"))
}

fn port_runtime_error(error: rustok_api::PortError) -> StorefrontCheckoutRuntimeError {
    StorefrontCheckoutRuntimeError::from_port_error(error)
}

#[cfg(test)]
mod shipping_selection_tests {
    use super::*;
    use rustok_api::{HostRuntimeContext, PortError, PortErrorKind};
    use rustok_fulfillment_ports::{
        ListAllShippingOptionProjectionsRequest, ListShippingOptionProjectionsRequest,
        ReadShippingOptionProjectionRequest, ShippingOptionAdminReadPort,
        ShippingOptionReadBinding, ShippingOptionResponse,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct SelectedShipping(AtomicUsize);

    #[async_trait::async_trait]
    impl ShippingOptionReadPort for SelectedShipping {
        async fn list_shipping_option_projections(
            &self,
            _: PortContext,
            _: ListShippingOptionProjectionsRequest,
        ) -> Result<Vec<ShippingOptionResponse>, PortError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(PortError::unavailable(
                "test.selected_shipping",
                "selected shipping refusal",
            ))
        }
        async fn read_shipping_option_projection(
            &self,
            _: PortContext,
            _: ReadShippingOptionProjectionRequest,
        ) -> Result<ShippingOptionResponse, PortError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(PortError::unavailable(
                "test.selected_shipping",
                "selected shipping refusal",
            ))
        }
    }

    #[async_trait::async_trait]
    impl ShippingOptionAdminReadPort for SelectedShipping {
        async fn list_all_shipping_option_projections(
            &self,
            _: PortContext,
            _: ListAllShippingOptionProjectionsRequest,
        ) -> Result<Vec<ShippingOptionResponse>, PortError> {
            Err(PortError::unavailable(
                "test.selected_shipping",
                "selected shipping refusal",
            ))
        }
    }

    #[tokio::test]
    async fn checkout_shipping_uses_public_selection_and_respects_withdrawal() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let selected = Arc::new(SelectedShipping::default());
        let stale = Arc::new(SelectedShipping::default());
        let binding = ShippingOptionReadBinding {
            storefront: selected.clone(),
            admin: selected.clone(),
        };
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(ShippingOptionReadBinding {
                storefront: stale.clone(),
                admin: stale.clone(),
            })
            .with_shared_value(Some(binding));
        let context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::service("checkout-test"),
            "en",
            "shipping",
        );
        let request = ReadShippingOptionProjectionRequest {
            shipping_option_id: Uuid::new_v4(),
            requested_locale: Some("en".into()),
            tenant_default_locale: Some("en".into()),
        };
        let checkout =
            StorefrontCheckoutRuntime::from_host_shipping_option_reader(&host, events.clone());
        let error = checkout
            .selected_shipping_option_read_port()
            .read_shipping_option_projection(context.clone(), request.clone())
            .await
            .unwrap_err();
        assert_eq!(error.code, "test.selected_shipping");
        assert_eq!(selected.0.load(Ordering::SeqCst), 1);
        assert_eq!(stale.0.load(Ordering::SeqCst), 0);

        let host = host.with_shared_value::<Option<ShippingOptionReadBinding>>(None);
        let checkout = StorefrontCheckoutRuntime::from_host_shipping_option_reader(&host, events);
        let error = checkout
            .selected_shipping_option_read_port()
            .read_shipping_option_projection(context, request)
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Unavailable);
        assert_eq!(error.code, "fulfillment.shipping_option_read_unavailable");
        assert_eq!(selected.0.load(Ordering::SeqCst), 1);
        assert_eq!(stale.0.load(Ordering::SeqCst), 0);
    }
}
