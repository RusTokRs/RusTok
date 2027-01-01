use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions};
use rustok_api::{AuthContext, RequestContext, graphql::GraphqlRuntimeInputs};
use rustok_cart_ports::CartStorefrontPort;
#[cfg(test)]
use rustok_fulfillment::in_process_shipping_option_read_port;
use rustok_fulfillment_ports::{
    FulfillmentLifecycleReadBinding, FulfillmentReadPort, ShippingOptionAdminCommandBinding,
    ShippingOptionAdminCommandPort, ShippingOptionAdminCommandRuntime, ShippingOptionAdminReadPort,
    ShippingOptionReadBinding, ShippingOptionReadPort,
};
use rustok_order_ports::OrderReadPort;
use rustok_order_ports::{
    OrderAdminCommandPort, OrderAdminCommandRuntime, OrderPostOrderCommandPort,
    OrderPostOrderCommandRuntime,
};
#[cfg(test)]
use rustok_product::{ProductCatalogCommandRuntime, ProductCatalogReadRuntime};
use sea_orm::DatabaseConnection;

mod fulfillment_commands;
mod fulfillment_lifecycle_reads;
mod payment_commands;
mod payment_reads;
mod shipping_option_reads;
pub use fulfillment_commands::CommerceFulfillmentCommandRuntime;
pub(crate) use fulfillment_commands::{
    selected_fulfillment_admin_command_from_host,
    selected_fulfillment_admin_create_command_from_host,
};
pub use payment_commands::CommercePaymentCommandRuntime;
pub(crate) use payment_commands::{
    payment_command_runtime_from_context, selected_payment_admin_collection_command_from_host,
    selected_payment_admin_refund_command_from_host, selected_payment_collection_from_host,
    selected_payment_command_runtime_from_host,
};
pub use payment_reads::CommercePaymentReadRuntime;
pub(crate) use payment_reads::{
    payment_read_runtime_from_context, selected_payment_admin_read_from_host,
    selected_payment_cart_read_from_host, selected_payment_order_read_from_host,
    selected_payment_read_runtime_from_host,
};

/// Host-selected shipping-option read ports used by mounted commerce GraphQL resolvers.
///
/// The application host composes this runtime once and carries it through
/// `HostRuntimeContext`. Directly embedded schemas that do not install the mounted
/// extension explicitly supply the same public read pair; absence fails closed.
#[derive(Clone)]
pub struct CommerceShippingOptionReadRuntime {
    shipping_option_reads: Arc<dyn ShippingOptionReadPort>,
    shipping_option_admin_reads: Arc<dyn ShippingOptionAdminReadPort>,
}

impl CommerceShippingOptionReadRuntime {
    pub fn new(
        shipping_option_reads: Arc<dyn ShippingOptionReadPort>,
        shipping_option_admin_reads: Arc<dyn ShippingOptionAdminReadPort>,
    ) -> Self {
        let scoped = Arc::new(shipping_option_reads::ScopedShippingOptionReads {
            storefront: shipping_option_reads,
            admin: shipping_option_admin_reads,
        });
        Self {
            shipping_option_reads: scoped.clone(),
            shipping_option_admin_reads: scoped,
        }
    }

    pub fn unavailable() -> Self {
        let port = Arc::new(shipping_option_reads::WithheldShippingOptionReads);
        Self::new(port.clone(), port)
    }

    pub fn binding(&self) -> ShippingOptionReadBinding {
        ShippingOptionReadBinding {
            storefront: self.shipping_option_read_port(),
            admin: self.shipping_option_admin_read_port(),
        }
    }

    pub fn shipping_option_read_port(&self) -> Arc<dyn ShippingOptionReadPort> {
        self.shipping_option_reads.clone()
    }

    pub fn shipping_option_admin_read_port(&self) -> Arc<dyn ShippingOptionAdminReadPort> {
        self.shipping_option_admin_reads.clone()
    }

    #[cfg(test)]
    pub fn cart_shipping_runtime(&self) -> rustok_cart::CartShippingRuntime {
        rustok_cart::CartShippingRuntime::new(self.shipping_option_read_port()).with_locale_policy(
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )
    }
}

pub(crate) fn selected_shipping_option_read_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> CommerceShippingOptionReadRuntime {
    if let Some(explicit) = host.shared_get::<Option<ShippingOptionReadBinding>>() {
        return explicit
            .map(|binding| {
                host.shared_get::<CommerceShippingOptionReadRuntime>()
                    .filter(|runtime| {
                        Arc::ptr_eq(&runtime.shipping_option_read_port(), &binding.storefront)
                            && Arc::ptr_eq(
                                &runtime.shipping_option_admin_read_port(),
                                &binding.admin,
                            )
                    })
                    .unwrap_or_else(|| {
                        CommerceShippingOptionReadRuntime::new(binding.storefront, binding.admin)
                    })
            })
            .unwrap_or_else(CommerceShippingOptionReadRuntime::unavailable);
    }
    host.shared_get::<ShippingOptionReadBinding>()
        .map(|binding| CommerceShippingOptionReadRuntime::new(binding.storefront, binding.admin))
        .or_else(|| host.shared_get::<CommerceShippingOptionReadRuntime>())
        .unwrap_or_else(CommerceShippingOptionReadRuntime::unavailable)
}

pub(crate) fn shipping_option_read_runtime_from_context(
    ctx: &Context<'_>,
) -> CommerceShippingOptionReadRuntime {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.shipping_option_read_runtime();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_shipping_option_read_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<ShippingOptionReadBinding>>() {
        return selected
            .clone()
            .map(|binding| {
                CommerceShippingOptionReadRuntime::new(binding.storefront, binding.admin)
            })
            .unwrap_or_else(CommerceShippingOptionReadRuntime::unavailable);
    }
    ctx.data_opt::<ShippingOptionReadBinding>()
        .cloned()
        .map(|binding| CommerceShippingOptionReadRuntime::new(binding.storefront, binding.admin))
        .or_else(|| ctx.data_opt::<CommerceShippingOptionReadRuntime>().cloned())
        .unwrap_or_else(CommerceShippingOptionReadRuntime::unavailable)
}

/// Explicit embedded composition for callers that intentionally choose a local
/// Fulfillment implementation. Cart never constructs that implementation.
#[cfg(test)]
pub(crate) fn native_cart_shipping_runtime(
    db: DatabaseConnection,
) -> rustok_cart::CartShippingRuntime {
    rustok_cart::CartShippingRuntime::new(in_process_shipping_option_read_port(db))
        .with_locale_policy(Some(
            rustok_test_utils::locale_policy::fixture_channel_locale_policy(),
        ))
        .with_region_tax_policy(native_cart_region_tax_policy())
        .with_tax_calculation_port(rustok_tax::in_process_tax_calculation_port())
}

#[cfg(test)]
pub(crate) fn native_cart_region_tax_policy() -> rustok_cart::CartRegionTaxPolicyRuntime {
    rustok_cart::CartRegionTaxPolicyRuntime::new(
        rustok_region::read_region_tax_policy_projection_in_tx,
    )
}

type SelectedCartPromotion = Arc<dyn rustok_cart_ports::CartPromotionPort>;

pub fn selected_cart_promotion_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<SelectedCartPromotion> {
    host.shared_get::<Option<SelectedCartPromotion>>()
        .unwrap_or_else(|| host.shared_get::<SelectedCartPromotion>())
}

pub(crate) fn selected_cart_promotion_from_context(
    ctx: &Context<'_>,
) -> Option<SelectedCartPromotion> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.cart_promotion_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_cart_promotion_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<SelectedCartPromotion>>() {
        return selected.clone();
    }
    ctx.data_opt::<SelectedCartPromotion>().cloned()
}

/// Host-selected fulfillment lifecycle projection read port.
///
/// The runtime is separate from shipping-option reads so hosts can select different adapters.
/// Mounted and detached resolvers consume the explicitly selected reader;
/// an absent binding is a typed refusal, never a local Fulfillment owner.
#[derive(Clone)]
pub struct CommerceFulfillmentLifecycleReadRuntime {
    fulfillment_reads: Arc<dyn FulfillmentReadPort>,
}

impl CommerceFulfillmentLifecycleReadRuntime {
    pub fn new(fulfillment_reads: Arc<dyn FulfillmentReadPort>) -> Self {
        Self { fulfillment_reads }
    }

    pub fn from_module_reader(reader: Arc<dyn FulfillmentReadPort>) -> Self {
        Self::new(Arc::new(
            fulfillment_lifecycle_reads::ScopedFulfillmentReader(reader),
        ))
    }

    pub fn unavailable() -> Self {
        Self::new(Arc::new(
            fulfillment_lifecycle_reads::WithheldFulfillmentReader,
        ))
    }

    pub fn fulfillment_read_port(&self) -> Arc<dyn FulfillmentReadPort> {
        self.fulfillment_reads.clone()
    }
}

/// The optional public slot has precedence over stale bare and legacy bindings.
pub(crate) fn selected_fulfillment_lifecycle_read_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> CommerceFulfillmentLifecycleReadRuntime {
    type Read = Arc<dyn FulfillmentReadPort>;
    if let Some(selected) = host.shared_get::<Option<Read>>() {
        return selected
            .map(|reader| {
                host.shared_get::<CommerceFulfillmentLifecycleReadRuntime>()
                    .filter(|runtime| Arc::ptr_eq(&runtime.fulfillment_read_port(), &reader))
                    .unwrap_or_else(|| {
                        CommerceFulfillmentLifecycleReadRuntime::from_module_reader(reader)
                    })
            })
            .unwrap_or_else(CommerceFulfillmentLifecycleReadRuntime::unavailable);
    }
    host.shared_get::<FulfillmentLifecycleReadBinding>()
        .and_then(|binding| binding.reader())
        .or_else(|| host.shared_get::<Read>())
        .map(CommerceFulfillmentLifecycleReadRuntime::from_module_reader)
        .or_else(|| host.shared_get::<CommerceFulfillmentLifecycleReadRuntime>())
        .unwrap_or_else(CommerceFulfillmentLifecycleReadRuntime::unavailable)
}

pub(crate) fn fulfillment_lifecycle_read_runtime_from_context(
    ctx: &Context<'_>,
) -> CommerceFulfillmentLifecycleReadRuntime {
    type Read = Arc<dyn FulfillmentReadPort>;
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.fulfillment_lifecycle_read_runtime();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_fulfillment_lifecycle_read_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<Read>>() {
        return selected
            .clone()
            .map(CommerceFulfillmentLifecycleReadRuntime::from_module_reader)
            .unwrap_or_else(CommerceFulfillmentLifecycleReadRuntime::unavailable);
    }
    ctx.data_opt::<FulfillmentLifecycleReadBinding>()
        .and_then(|binding| binding.reader())
        .or_else(|| ctx.data_opt::<Read>().cloned())
        .map(CommerceFulfillmentLifecycleReadRuntime::from_module_reader)
        .or_else(|| {
            ctx.data_opt::<CommerceFulfillmentLifecycleReadRuntime>()
                .cloned()
        })
        .unwrap_or_else(CommerceFulfillmentLifecycleReadRuntime::unavailable)
}

/// Host-selected complete Order projection read capability.
#[derive(Clone)]
pub struct CommerceOrderReadRuntime {
    order_reads: Option<Arc<dyn OrderReadPort>>,
}

impl CommerceOrderReadRuntime {
    pub fn new(order_reads: Arc<dyn OrderReadPort>) -> Self {
        Self {
            order_reads: Some(order_reads),
        }
    }

    pub fn unavailable() -> Self {
        Self { order_reads: None }
    }

    pub fn selected_order_read_port(&self) -> Option<Arc<dyn OrderReadPort>> {
        self.order_reads.clone()
    }

    pub fn order_read_port(&self) -> Arc<dyn OrderReadPort> {
        self.selected_order_read_port()
            .unwrap_or_else(|| Arc::new(rustok_order_ports::UnavailableOrderReadPort))
    }
}

type OrderRead = Arc<dyn OrderReadPort>;

/// Explicit absence overrides even a previously composed or stale bare provider.
pub(crate) fn selected_order_read_runtime_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<CommerceOrderReadRuntime> {
    if let Some(selected) = host.shared_get::<Option<OrderRead>>() {
        return Some(
            selected
                .map(CommerceOrderReadRuntime::new)
                .unwrap_or_else(CommerceOrderReadRuntime::unavailable),
        );
    }
    host.shared_get::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.read())
        .or_else(|| host.shared_get::<OrderRead>())
        .map(CommerceOrderReadRuntime::new)
        .or_else(|| host.shared_get::<CommerceOrderReadRuntime>())
}

/// Resolver selects from mounted data, explicit host inputs, or an explicitly
/// composed detached fixture. There is no resolver-local native owner fallback.
pub(crate) fn order_read_runtime_from_context(ctx: &Context<'_>) -> CommerceOrderReadRuntime {
    if let Some(runtime) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return runtime.order_read_runtime();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_order_read_runtime_from_host(inputs.host())
            .unwrap_or_else(CommerceOrderReadRuntime::unavailable);
    }
    if let Some(selected) = ctx.data_opt::<Option<OrderRead>>() {
        return selected
            .clone()
            .map(CommerceOrderReadRuntime::new)
            .unwrap_or_else(CommerceOrderReadRuntime::unavailable);
    }
    ctx.data_opt::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.read())
        .or_else(|| ctx.data_opt::<OrderRead>().cloned())
        .map(CommerceOrderReadRuntime::new)
        .or_else(|| ctx.data_opt::<CommerceOrderReadRuntime>().cloned())
        .unwrap_or_else(CommerceOrderReadRuntime::unavailable)
}

/// Request-owned normalized public channel used by GraphQL fulfillment owner reads.
///
/// The value comes from trusted `RequestContext` data at the actual resolver,
/// including detached GraphQL requests; it is not inferred from owner storage.
#[derive(Clone, Default)]
pub(crate) struct CommerceFulfillmentReadCallContext {
    channel: Option<String>,
}

impl CommerceFulfillmentReadCallContext {
    pub(crate) fn from_graphql_context(ctx: &Context<'_>) -> Self {
        let channel = ctx
            .data_opt::<RequestContext>()
            .and_then(crate::storefront_channel::public_channel_slug_from_request);
        Self { channel }
    }

    pub(crate) fn channel(&self) -> Option<&str> {
        self.channel.as_deref()
    }
}

#[cfg(test)]
pub(crate) fn native_pricing_channel_runtime(
    db: DatabaseConnection,
) -> Option<rustok_pricing::PricingChannelRuntime> {
    Some(rustok_pricing::PricingChannelRuntime::from(
        rustok_channel::ports::in_process_channel_reference_runtime(db),
    ))
}

type RelationsRead = Arc<dyn rustok_product_relations_ports::ProductRelationsReadPort>;
type RelationsWrite = Arc<dyn rustok_product_relations_ports::ProductRelationsWritePort>;

fn selected_relations_read_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<RelationsRead> {
    host.shared_get::<Option<RelationsRead>>()
        .unwrap_or_else(|| host.shared_get::<RelationsRead>())
}
fn selected_relations_write_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<RelationsWrite> {
    host.shared_get::<Option<RelationsWrite>>()
        .unwrap_or_else(|| host.shared_get::<RelationsWrite>())
}

pub(crate) fn selected_relations_read_port(ctx: &Context<'_>) -> Option<RelationsRead> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.relations_read_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_relations_read_from_host(inputs.host());
    }
    // Explicitly detached schemas can supply a public capability, not an
    // implicit owner runtime. A missing provider is authoritative here too.
    ctx.data_opt::<RelationsRead>().cloned()
}

pub(crate) fn selected_relations_write_port(ctx: &Context<'_>) -> Option<RelationsWrite> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.relations_write_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_relations_write_from_host(inputs.host());
    }
    ctx.data_opt::<RelationsWrite>().cloned()
}

type BundlesRead = Arc<dyn rustok_product_bundles_ports::ProductBundlesReadPort>;
type BundlesWrite = Arc<dyn rustok_product_bundles_ports::ProductBundlesWritePort>;

fn selected_bundles_read_from_host(host: &rustok_api::HostRuntimeContext) -> Option<BundlesRead> {
    host.shared_get::<Option<BundlesRead>>()
        .unwrap_or_else(|| host.shared_get::<BundlesRead>())
}
fn selected_bundles_write_from_host(host: &rustok_api::HostRuntimeContext) -> Option<BundlesWrite> {
    host.shared_get::<Option<BundlesWrite>>()
        .unwrap_or_else(|| host.shared_get::<BundlesWrite>())
}

pub(crate) fn selected_bundles_read_port(ctx: &Context<'_>) -> Option<BundlesRead> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.bundles_read_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_bundles_read_from_host(inputs.host());
    }
    // Explicitly detached schemas can supply a public capability, not an
    // implicit owner runtime. A missing provider is authoritative here too.
    ctx.data_opt::<BundlesRead>().cloned()
}

pub(crate) fn selected_bundles_write_port(ctx: &Context<'_>) -> Option<BundlesWrite> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.bundles_write_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_bundles_write_from_host(inputs.host());
    }
    ctx.data_opt::<BundlesWrite>().cloned()
}

type BrandRead = Arc<dyn rustok_brand_ports::BrandCatalogReadPort>;
type BrandWrite = Arc<dyn rustok_brand_ports::BrandCatalogWritePort>;

fn selected_brand_read_from_host(host: &rustok_api::HostRuntimeContext) -> Option<BrandRead> {
    host.shared_get::<Option<BrandRead>>()
        .unwrap_or_else(|| host.shared_get::<BrandRead>())
}
fn selected_brand_write_from_host(host: &rustok_api::HostRuntimeContext) -> Option<BrandWrite> {
    host.shared_get::<Option<BrandWrite>>()
        .unwrap_or_else(|| host.shared_get::<BrandWrite>())
}
pub(crate) fn selected_brand_read_port(ctx: &Context<'_>) -> Option<BrandRead> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.brand_read_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_brand_read_from_host(inputs.host());
    }
    ctx.data_opt::<BrandRead>().cloned()
}
pub(crate) fn selected_brand_write_port(ctx: &Context<'_>) -> Option<BrandWrite> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.brand_write_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_brand_write_from_host(inputs.host());
    }
    ctx.data_opt::<BrandWrite>().cloned()
}

// Selected public Product capabilities. A legacy bare port remains valid;
// an explicitly absent slot is authoritative and a concrete runtime is not a port.
pub(crate) fn selected_product_read_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>> {
    host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>()
        .unwrap_or_else(|| {
            host.shared_get::<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>()
        })
}
fn selected_product_schema_read_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>> {
    host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>>>()
        .unwrap_or_else(|| {
            host.shared_get::<Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>>()
        })
}
fn selected_product_schema_write_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>> {
    host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>>>()
        .unwrap_or_else(|| {
            host.shared_get::<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>>()
        })
}
pub(crate) fn selected_product_command_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>> {
    host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>>()
        .unwrap_or_else(|| {
            host.shared_get::<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>()
        })
}

pub(crate) fn selected_product_catalog_read_port(
    ctx: &Context<'_>,
) -> Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.product_catalog_read_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_product_read_from_host(inputs.host());
    }
    ctx.data_opt::<Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>()
        .cloned()
        .unwrap_or_else(|| {
            ctx.data_opt::<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>()
                .cloned()
        })
}

pub(crate) fn selected_product_schema_read_port(
    ctx: &Context<'_>,
) -> Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.product_schema_read_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_product_schema_read_from_host(inputs.host());
    }
    ctx.data_opt::<Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>>>()
        .cloned()
        .unwrap_or_else(|| {
            ctx.data_opt::<Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>>()
                .cloned()
        })
}

pub(crate) fn selected_product_command_port(
    ctx: &Context<'_>,
) -> Option<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.product_catalog_command_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_product_command_from_host(inputs.host());
    }
    ctx.data_opt::<Option<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>>()
        .cloned()
        .unwrap_or_else(|| {
            ctx.data_opt::<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>()
                .cloned()
        })
}

pub(crate) fn selected_product_schema_write_port(
    ctx: &Context<'_>,
) -> Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.product_schema_write_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_product_schema_write_from_host(inputs.host());
    }
    ctx.data_opt::<Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>>>()
        .cloned()
        .unwrap_or_else(|| {
            ctx.data_opt::<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>>()
                .cloned()
        })
}

pub(crate) fn selected_product_detail_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>> {
    host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>>()
        .unwrap_or_else(|| {
            host.shared_get::<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>()
        })
}
pub(crate) fn selected_product_http_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_product_ports::ProductStorefrontHttpReadPort>> {
    host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductStorefrontHttpReadPort>>>()
        .unwrap_or_else(|| {
            host.shared_get::<Arc<dyn rustok_product_ports::ProductStorefrontHttpReadPort>>()
        })
}
fn selected_product_list_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<rustok_product_ports::ProductStorefrontCatalogListRuntime> {
    host.shared_get::<Option<rustok_product_ports::ProductStorefrontCatalogListRuntime>>()
        .unwrap_or_else(|| {
            host.shared_get::<rustok_product_ports::ProductStorefrontCatalogListRuntime>()
        })
}
pub(crate) fn selected_product_storefront_list_port(
    ctx: &Context<'_>,
) -> Option<rustok_product_ports::ProductStorefrontCatalogListRuntime> {
    type List = rustok_product_ports::ProductStorefrontCatalogListRuntime;
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.product_storefront_catalog_list_runtime.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_product_list_from_host(inputs.host());
    }
    ctx.data_opt::<Option<List>>()
        .cloned()
        .unwrap_or_else(|| ctx.data_opt::<List>().cloned())
}

pub(crate) fn selected_product_detail_port(
    ctx: &Context<'_>,
) -> Option<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.product_detail_read_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_product_detail_from_host(inputs.host());
    }
    ctx.data_opt::<Option<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>>()
        .cloned()
        .unwrap_or_else(|| {
            ctx.data_opt::<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>()
                .cloned()
        })
}
pub(crate) fn selected_pricing_read_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_pricing_ports::PricingReadPort>> {
    host.shared_get::<Option<Arc<dyn rustok_pricing_ports::PricingReadPort>>>()
        .unwrap_or_else(|| host.shared_get::<Arc<dyn rustok_pricing_ports::PricingReadPort>>())
}
fn selected_pricing_write_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_pricing_ports::PricingWritePort>> {
    host.shared_get::<Option<Arc<dyn rustok_pricing_ports::PricingWritePort>>>()
        .unwrap_or_else(|| host.shared_get::<Arc<dyn rustok_pricing_ports::PricingWritePort>>())
}
type PricingRead = Arc<dyn rustok_pricing_ports::PricingReadPort>;
type PricingWrite = Arc<dyn rustok_pricing_ports::PricingWritePort>;

pub(crate) fn selected_pricing_write_port(ctx: &Context<'_>) -> Option<PricingWrite> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.pricing_write_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_pricing_write_from_host(inputs.host());
    }
    ctx.data_opt::<Option<PricingWrite>>()
        .cloned()
        .unwrap_or_else(|| ctx.data_opt::<PricingWrite>().cloned())
}
/// Native Inventory cancellation capability. Explicit withdrawal wins over legacy bare bindings.
pub(crate) fn selected_inventory_cancellation_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<
    rustok_inventory_ports::InventoryCheckoutCancellationNativePort<sea_orm::DatabaseTransaction>,
> {
    type Reference = rustok_inventory_ports::InventoryCheckoutCancellationNativePort<
        sea_orm::DatabaseTransaction,
    >;
    host.shared_get::<Option<Reference>>()
        .unwrap_or_else(|| host.shared_get::<Reference>())
}

fn selected_inventory_cancellation_from_context(
    ctx: &Context<'_>,
) -> Option<
    rustok_inventory_ports::InventoryCheckoutCancellationNativePort<sea_orm::DatabaseTransaction>,
> {
    type Reference = rustok_inventory_ports::InventoryCheckoutCancellationNativePort<
        sea_orm::DatabaseTransaction,
    >;
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.inventory_cancellation.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_inventory_cancellation_from_host(inputs.host());
    }
    ctx.data_opt::<Option<Reference>>()
        .cloned()
        .unwrap_or_else(|| ctx.data_opt::<Reference>().cloned())
}

pub(crate) fn selected_order_compensation_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_order_ports::CheckoutOrderCompensationPort>> {
    type OrderCompensation = Arc<dyn rustok_order_ports::CheckoutOrderCompensationPort>;
    host.shared_get::<Option<OrderCompensation>>()
        .unwrap_or_else(|| host.shared_get::<OrderCompensation>())
}

pub fn selected_inventory_shipment_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<rustok_inventory_ports::InventoryShipmentNativePort<sea_orm::DatabaseTransaction>> {
    type Shipment =
        rustok_inventory_ports::InventoryShipmentNativePort<sea_orm::DatabaseTransaction>;
    host.shared_get::<Option<Shipment>>()
        .unwrap_or_else(|| host.shared_get::<Shipment>())
}

pub(crate) fn selected_return_restock_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_inventory_ports::InventoryReturnRestockPort>> {
    type Restock = Arc<dyn rustok_inventory_ports::InventoryReturnRestockPort>;
    host.shared_get::<Option<Restock>>()
        .unwrap_or_else(|| host.shared_get::<Restock>())
}

fn selected_return_restock_from_context(
    ctx: &Context<'_>,
) -> Option<Arc<dyn rustok_inventory_ports::InventoryReturnRestockPort>> {
    type Restock = Arc<dyn rustok_inventory_ports::InventoryReturnRestockPort>;
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.return_restock_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>() {
        return selected_return_restock_from_host(inputs.host());
    }
    ctx.data_opt::<Option<Restock>>()
        .cloned()
        .unwrap_or_else(|| ctx.data_opt::<Restock>().cloned())
}

type SelectedPaymentExecution = Arc<dyn rustok_payment_ports::CheckoutPaymentExecutionPort>;
pub(crate) fn selected_checkout_payment_execution_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<SelectedPaymentExecution> {
    if let Some(selected) = host.shared_get::<Option<SelectedPaymentExecution>>() {
        return selected;
    }
    host.shared_get::<rustok_payment_ports::PaymentCommerceBinding>()
        .and_then(|binding| binding.checkout_execution())
        .or_else(|| host.shared_get::<SelectedPaymentExecution>())
}
pub(crate) fn selected_checkout_payment_execution_from_context(
    ctx: &Context<'_>,
) -> Option<SelectedPaymentExecution> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.payment_execution_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_checkout_payment_execution_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<SelectedPaymentExecution>>() {
        return selected.clone();
    }
    ctx.data_opt::<rustok_payment_ports::PaymentCommerceBinding>()
        .and_then(|binding| binding.checkout_execution())
        .or_else(|| ctx.data_opt::<SelectedPaymentExecution>().cloned())
}

type CheckoutCartAdmission = Arc<dyn rustok_cart_ports::StorefrontCheckoutAdmissionPort>;

pub(crate) fn selected_checkout_cart_admission_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<CheckoutCartAdmission> {
    host.shared_get::<Option<CheckoutCartAdmission>>()
        .unwrap_or_else(|| host.shared_get::<CheckoutCartAdmission>())
}

pub(crate) fn selected_checkout_cart_admission_from_context(
    ctx: &Context<'_>,
) -> Option<CheckoutCartAdmission> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.cart_checkout_admission.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_checkout_cart_admission_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<CheckoutCartAdmission>>() {
        return selected.clone();
    }
    ctx.data_opt::<CheckoutCartAdmission>().cloned()
}

pub(crate) fn selected_checkout_cart_transaction_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<crate::CheckoutCartTransaction> {
    host.shared_get::<Option<crate::CheckoutCartTransaction>>()
        .unwrap_or_else(|| host.shared_get::<crate::CheckoutCartTransaction>())
}

pub(crate) fn selected_checkout_cart_transaction_from_context(
    ctx: &Context<'_>,
) -> Option<crate::CheckoutCartTransaction> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.cart_transaction.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_checkout_cart_transaction_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<crate::CheckoutCartTransaction>>() {
        return selected.clone();
    }
    ctx.data_opt::<crate::CheckoutCartTransaction>().cloned()
}

pub(crate) fn selected_checkout_payment_admission_fence_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<crate::CheckoutPaymentAdmissionFence> {
    host.shared_get::<Option<crate::CheckoutPaymentAdmissionFence>>()
        .unwrap_or_else(|| host.shared_get::<crate::CheckoutPaymentAdmissionFence>())
}

pub(crate) fn selected_checkout_payment_admission_fence_from_context(
    ctx: &Context<'_>,
) -> Option<crate::CheckoutPaymentAdmissionFence> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.payment_admission_fence.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_checkout_payment_admission_fence_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<crate::CheckoutPaymentAdmissionFence>>() {
        return selected.clone();
    }
    ctx.data_opt::<crate::CheckoutPaymentAdmissionFence>()
        .cloned()
}

type SelectedPaymentCompensation = Arc<dyn rustok_payment_ports::CheckoutPaymentCompensationPort>;
pub(crate) fn selected_checkout_payment_compensation_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<SelectedPaymentCompensation> {
    if let Some(selected) = host.shared_get::<Option<SelectedPaymentCompensation>>() {
        return selected;
    }
    host.shared_get::<rustok_payment_ports::PaymentCommerceBinding>()
        .and_then(|binding| binding.checkout_compensation())
        .or_else(|| host.shared_get::<SelectedPaymentCompensation>())
}
pub(crate) fn selected_checkout_payment_compensation_from_context(
    ctx: &Context<'_>,
) -> Option<SelectedPaymentCompensation> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.payment_compensation_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_checkout_payment_compensation_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<SelectedPaymentCompensation>>() {
        return selected.clone();
    }
    ctx.data_opt::<rustok_payment_ports::PaymentCommerceBinding>()
        .and_then(|binding| binding.checkout_compensation())
        .or_else(|| ctx.data_opt::<SelectedPaymentCompensation>().cloned())
}

type CheckoutFulfillmentPort = Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>;

pub(crate) fn selected_checkout_fulfillment_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<CheckoutFulfillmentPort> {
    if let Some(selected) = host.shared_get::<Option<CheckoutFulfillmentPort>>() {
        return selected;
    }
    host.shared_get::<rustok_fulfillment_ports::CheckoutFulfillmentExecutionBinding>()
        .and_then(|binding| binding.port())
        .or_else(|| host.shared_get::<CheckoutFulfillmentPort>())
}

pub(crate) fn selected_checkout_fulfillment_from_context(
    ctx: &Context<'_>,
) -> Option<CheckoutFulfillmentPort> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.fulfillment_execution_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_checkout_fulfillment_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<CheckoutFulfillmentPort>>() {
        return selected.clone();
    }
    ctx.data_opt::<rustok_fulfillment_ports::CheckoutFulfillmentExecutionBinding>()
        .and_then(|binding| binding.port())
        .or_else(|| ctx.data_opt::<CheckoutFulfillmentPort>().cloned())
}

type CheckoutOrderSettlementPort = Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>;

pub(crate) fn selected_checkout_order_settlement_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<CheckoutOrderSettlementPort> {
    if let Some(selected) = host.shared_get::<Option<CheckoutOrderSettlementPort>>() {
        return selected;
    }
    host.shared_get::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.checkout_payment_settlement())
        .or_else(|| host.shared_get::<CheckoutOrderSettlementPort>())
}

pub(crate) fn selected_checkout_order_settlement_from_context(
    ctx: &Context<'_>,
) -> Option<CheckoutOrderSettlementPort> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.checkout_order_settlement.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_checkout_order_settlement_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<CheckoutOrderSettlementPort>>() {
        return selected.clone();
    }
    ctx.data_opt::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.checkout_payment_settlement())
        .or_else(|| ctx.data_opt::<CheckoutOrderSettlementPort>().cloned())
}

type CheckoutOrderProjectionPort = Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>;

pub(crate) fn selected_checkout_order_projection_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<CheckoutOrderProjectionPort> {
    if let Some(selected) = host.shared_get::<Option<CheckoutOrderProjectionPort>>() {
        return selected;
    }
    host.shared_get::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.checkout_order_projection())
        .or_else(|| host.shared_get::<CheckoutOrderProjectionPort>())
}

pub(crate) fn selected_checkout_order_projection_from_context(
    ctx: &Context<'_>,
) -> Option<CheckoutOrderProjectionPort> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.checkout_order_projection.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_checkout_order_projection_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<CheckoutOrderProjectionPort>>() {
        return selected.clone();
    }
    ctx.data_opt::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.checkout_order_projection())
        .or_else(|| ctx.data_opt::<CheckoutOrderProjectionPort>().cloned())
}

type CheckoutOrderLifecycle = rustok_order_ports::CheckoutOrderLifecycleBinding;

pub(crate) fn selected_checkout_order_lifecycle_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<CheckoutOrderLifecycle> {
    if let Some(selected) = host.shared_get::<Option<CheckoutOrderLifecycle>>() {
        return selected;
    }
    host.shared_get::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.checkout_order_lifecycle())
        .or_else(|| host.shared_get::<CheckoutOrderLifecycle>())
}

pub(crate) fn selected_checkout_order_lifecycle_from_context(
    ctx: &Context<'_>,
) -> Option<CheckoutOrderLifecycle> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.checkout_order_lifecycle.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_checkout_order_lifecycle_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<CheckoutOrderLifecycle>>() {
        return selected.clone();
    }
    ctx.data_opt::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.checkout_order_lifecycle())
        .or_else(|| ctx.data_opt::<CheckoutOrderLifecycle>().cloned())
}

type OrderCancellation =
    Arc<dyn rustok_order_ports::OrderCancellationTransactionPort<sea_orm::DatabaseTransaction>>;

pub(crate) fn selected_order_cancellation_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<OrderCancellation> {
    host.shared_get::<Option<OrderCancellation>>()
        .unwrap_or_else(|| host.shared_get::<OrderCancellation>())
}

fn selected_order_cancellation_from_context(ctx: &Context<'_>) -> Option<OrderCancellation> {
    if let Some(mounted) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return mounted.order_cancellation.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_order_cancellation_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<OrderCancellation>>() {
        return selected.clone();
    }
    ctx.data_opt::<OrderCancellation>().cloned()
}

pub(crate) fn selected_checkout_inventory_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<rustok_inventory_ports::InventoryCheckoutPorts> {
    type Checkout = rustok_inventory_ports::InventoryCheckoutPorts;
    host.shared_get::<Option<Checkout>>()
        .unwrap_or_else(|| host.shared_get::<Checkout>())
}

pub(crate) fn selected_inventory_availability_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_inventory_ports::InventoryReservationPort>> {
    host.shared_get::<Option<Arc<dyn rustok_inventory_ports::InventoryReservationPort>>>()
        .unwrap_or_else(|| {
            selected_checkout_inventory_from_host(host).map(|owner| owner.availability_port())
        })
}
type ChannelAdmission = Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>;

pub(crate) fn selected_channel_admission_port(ctx: &Context<'_>) -> Option<ChannelAdmission> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.stored_channel_admission.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return crate::storefront_channel::selected_channel_admission_from_host(inputs.host());
    }
    ctx.data_opt::<Option<ChannelAdmission>>()
        .cloned()
        .unwrap_or_else(|| ctx.data_opt::<ChannelAdmission>().cloned())
}

use rustok_channel_ports::SharedChannelLocalePolicyPort;

/// Use the host-selected storefront language policy.
/// An explicit absent slot is authoritative; no native owner fallback.
pub fn channel_locales_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<SharedChannelLocalePolicyPort> {
    host.shared_get::<Option<SharedChannelLocalePolicyPort>>()
        .unwrap_or_else(|| host.shared_get::<SharedChannelLocalePolicyPort>())
}

pub(crate) fn selected_channel_locales(ctx: &Context<'_>) -> Option<SharedChannelLocalePolicyPort> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.channel_locales.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return channel_locales_from_host(inputs.host());
    }
    ctx.data_opt::<Option<SharedChannelLocalePolicyPort>>()
        .cloned()
        .unwrap_or_else(|| ctx.data_opt::<SharedChannelLocalePolicyPort>().cloned())
}

type RegionRead = Arc<dyn rustok_region_ports::RegionReadPort>;

/// Explicit absence is authoritative; only absent slots use the legacy injected Arc.
pub fn selected_region_read_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<Arc<dyn rustok_region_ports::RegionReadPort>> {
    host.shared_get::<Option<RegionRead>>()
        .unwrap_or_else(|| host.shared_get::<RegionRead>())
}

pub(crate) fn selected_region_read_port(ctx: &Context<'_>) -> Option<RegionRead> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.region_read_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_region_read_from_host(inputs.host());
    }
    ctx.data_opt::<Option<RegionRead>>()
        .cloned()
        .unwrap_or_else(|| ctx.data_opt::<RegionRead>().cloned())
}

pub(crate) fn selected_pricing_read_port(ctx: &Context<'_>) -> Option<PricingRead> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.pricing_read_port.clone();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_pricing_read_from_host(inputs.host());
    }
    // A detached schema may select an owner without a native database.
    // An explicit None remains authoritative over a legacy bare Arc.
    ctx.data_opt::<Option<PricingRead>>()
        .cloned()
        .unwrap_or_else(|| ctx.data_opt::<PricingRead>().cloned())
}
pub(crate) fn selected_inventory_availability_port(
    ctx: &Context<'_>,
) -> Option<Arc<dyn rustok_inventory_ports::InventoryReservationPort>> {
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.inventory_availability_port.clone();
    }
    ctx.data_opt::<GraphqlRuntimeInputs>()
        .and_then(|inputs| selected_inventory_availability_from_host(inputs.host()))
}

/// Host-composed owner capabilities available to mounted Commerce GraphQL resolvers.
///
/// Payment is mandatory for the Commerce module and is therefore required from host composition.
/// Fulfillment remains an optional module capability; its GraphQL compatibility surfaces retain an
/// explicit owner-owned in-process adapter when that capability is not composed.
#[derive(Clone)]
pub struct CommerceGraphqlRuntimeData {
    cart_promotion_port: Option<SelectedCartPromotion>,
    cart_storefront_port: Arc<dyn CartStorefrontPort>,
    customer_read_port: Option<Arc<dyn rustok_customer_ports::CustomerReadPort>>,
    channel_locales: Option<SharedChannelLocalePolicyPort>,
    region_read_port: Option<RegionRead>,
    stored_channel_admission: Option<ChannelAdmission>,
    payment_execution_port: Option<SelectedPaymentExecution>,
    payment_admission_fence: Option<crate::CheckoutPaymentAdmissionFence>,
    cart_transaction: Option<crate::CheckoutCartTransaction>,
    cart_checkout_admission: Option<CheckoutCartAdmission>,
    payment_compensation_port: Option<SelectedPaymentCompensation>,
    #[cfg(feature = "marketplace-financial")]
    marketplace_financial_runtime: crate::MarketplaceFinancialRuntime,
    payment_read_runtime: CommercePaymentReadRuntime,
    payment_command_runtime: CommercePaymentCommandRuntime,
    fulfillment_command_runtime: CommerceFulfillmentCommandRuntime,
    fulfillment_execution_port: Option<CheckoutFulfillmentPort>,
    checkout_order_settlement: Option<CheckoutOrderSettlementPort>,
    checkout_order_projection: Option<CheckoutOrderProjectionPort>,
    checkout_order_lifecycle: Option<CheckoutOrderLifecycle>,
    order_cancellation: Option<OrderCancellation>,
    shipping_option_read_runtime: CommerceShippingOptionReadRuntime,
    shipping_option_admin_command_runtime: ShippingOptionAdminCommandRuntime,
    fulfillment_lifecycle_read_runtime: CommerceFulfillmentLifecycleReadRuntime,
    order_read_runtime: CommerceOrderReadRuntime,
    order_admin_command_runtime: OrderAdminCommandRuntime,
    order_post_order_command_runtime: OrderPostOrderCommandRuntime,
    brand_read_port: Option<BrandRead>,
    brand_write_port: Option<BrandWrite>,
    bundles_read_port: Option<BundlesRead>,
    bundles_write_port: Option<BundlesWrite>,
    relations_read_port: Option<RelationsRead>,
    relations_write_port: Option<RelationsWrite>,
    pricing_write_port: Option<Arc<dyn rustok_pricing_ports::PricingWritePort>>,
    product_storefront_catalog_list_runtime:
        Option<rustok_product_ports::ProductStorefrontCatalogListRuntime>,
    product_detail_read_port:
        Option<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>,
    product_catalog_command_port: Option<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>,
    product_schema_write_port: Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>>,
    product_schema_read_port: Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>>,
    product_catalog_read_port: Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>,
    pricing_read_port: Option<Arc<dyn rustok_pricing_ports::PricingReadPort>>,
    inventory_availability_port: Option<Arc<dyn rustok_inventory_ports::InventoryReservationPort>>,
    inventory_cancellation: Option<
        rustok_inventory_ports::InventoryCheckoutCancellationNativePort<
            sea_orm::DatabaseTransaction,
        >,
    >,
    return_restock_port: Option<Arc<dyn rustok_inventory_ports::InventoryReturnRestockPort>>,
}

impl CommerceGraphqlRuntimeData {
    #[cfg(feature = "marketplace-financial")]
    pub fn marketplace_financial_runtime(&self) -> crate::MarketplaceFinancialRuntime {
        self.marketplace_financial_runtime.clone()
    }

    pub fn payment_read_runtime(&self) -> CommercePaymentReadRuntime {
        self.payment_read_runtime.clone()
    }

    pub fn payment_command_runtime(&self) -> CommercePaymentCommandRuntime {
        self.payment_command_runtime.clone()
    }

    pub fn fulfillment_command_runtime(&self) -> CommerceFulfillmentCommandRuntime {
        self.fulfillment_command_runtime.clone()
    }

    pub fn shipping_option_read_runtime(&self) -> CommerceShippingOptionReadRuntime {
        self.shipping_option_read_runtime.clone()
    }

    pub fn shipping_option_admin_command_runtime(&self) -> ShippingOptionAdminCommandRuntime {
        self.shipping_option_admin_command_runtime.clone()
    }

    pub fn fulfillment_lifecycle_read_runtime(&self) -> CommerceFulfillmentLifecycleReadRuntime {
        self.fulfillment_lifecycle_read_runtime.clone()
    }

    pub fn order_read_runtime(&self) -> CommerceOrderReadRuntime {
        self.order_read_runtime.clone()
    }

    pub fn order_admin_command_runtime(&self) -> OrderAdminCommandRuntime {
        self.order_admin_command_runtime.clone()
    }

    pub fn order_post_order_command_runtime(&self) -> OrderPostOrderCommandRuntime {
        self.order_post_order_command_runtime.clone()
    }

    pub fn product_storefront_catalog_list_runtime(
        &self,
    ) -> Option<&rustok_product_ports::ProductStorefrontCatalogListRuntime> {
        self.product_storefront_catalog_list_runtime.as_ref()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CommerceGraphqlRuntimeError {
    #[error("commerce GraphQL requires {0} in host composition")]
    MissingHostDependency(&'static str),
    #[cfg(feature = "marketplace-financial")]
    #[error(
        "commerce marketplace-financial GraphQL requires MarketplaceFinancialRuntime in host composition"
    )]
    MissingMarketplaceFinancialRuntime,
}

/// Capability-owned factory consumed by manifest-generated schema composition.
pub fn attach_schema_data(
    inputs: &rustok_api::graphql::GraphqlRuntimeInputs,
) -> Result<CommerceGraphqlRuntimeData, CommerceGraphqlRuntimeError> {
    let payment_read_runtime = selected_payment_read_runtime_from_host(inputs.host()).ok_or(
        CommerceGraphqlRuntimeError::MissingHostDependency("CommercePaymentReadRuntime"),
    )?;
    let payment_command_runtime = selected_payment_command_runtime_from_host(inputs.host()).ok_or(
        CommerceGraphqlRuntimeError::MissingHostDependency("CommercePaymentCommandRuntime"),
    )?;
    let cart_storefront_port = selected_cart_storefront_from_host(inputs.host()).ok_or(
        CommerceGraphqlRuntimeError::MissingHostDependency("CartStorefrontPort"),
    )?;
    let order_read_runtime = selected_order_read_runtime_from_host(inputs.host()).ok_or(
        CommerceGraphqlRuntimeError::MissingHostDependency("CommerceOrderReadRuntime"),
    )?;
    let fulfillment_command_runtime =
        CommerceFulfillmentCommandRuntime::from_graphql_inputs(inputs);
    let fulfillment_lifecycle_read_runtime =
        selected_fulfillment_lifecycle_read_from_host(inputs.host());

    let product_catalog_command_port = inputs
        .shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>>()
        .or_else(|| {
            inputs
                .shared_get::<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>()
                .map(Some)
        })
        .ok_or(CommerceGraphqlRuntimeError::MissingHostDependency(
            "ProductCatalogCommandPort",
        ))?;
    Ok(CommerceGraphqlRuntimeData {
        cart_promotion_port: selected_cart_promotion_from_host(inputs.host()),
        cart_storefront_port,
        customer_read_port: inputs.shared_get::<Arc<dyn rustok_customer_ports::CustomerReadPort>>(),
        channel_locales: channel_locales_from_host(inputs.host()),
        region_read_port: selected_region_read_from_host(inputs.host()),
        stored_channel_admission: crate::storefront_channel::selected_channel_admission_from_host(
            inputs.host(),
        ),
        payment_execution_port: selected_checkout_payment_execution_from_host(inputs.host()),
        payment_admission_fence: selected_checkout_payment_admission_fence_from_host(inputs.host()),
        cart_transaction: selected_checkout_cart_transaction_from_host(inputs.host()),
        cart_checkout_admission: selected_checkout_cart_admission_from_host(inputs.host()),
        payment_compensation_port: selected_checkout_payment_compensation_from_host(inputs.host()),
        #[cfg(feature = "marketplace-financial")]
        marketplace_financial_runtime: inputs
            .shared_get::<crate::MarketplaceFinancialRuntime>()
            .ok_or(CommerceGraphqlRuntimeError::MissingMarketplaceFinancialRuntime)?,
        payment_read_runtime,
        payment_command_runtime,
        fulfillment_command_runtime,
        fulfillment_execution_port: selected_checkout_fulfillment_from_host(inputs.host()),
        checkout_order_settlement: selected_checkout_order_settlement_from_host(inputs.host()),
        checkout_order_projection: selected_checkout_order_projection_from_host(inputs.host()),
        checkout_order_lifecycle: selected_checkout_order_lifecycle_from_host(inputs.host()),
        order_cancellation: selected_order_cancellation_from_host(inputs.host()),
        shipping_option_read_runtime: selected_shipping_option_read_from_host(inputs.host()),
        shipping_option_admin_command_runtime: selected_shipping_option_admin_command_from_host(
            inputs.host(),
        ),
        fulfillment_lifecycle_read_runtime,
        order_read_runtime,
        order_admin_command_runtime: selected_order_admin_command_from_host(inputs.host()),
        order_post_order_command_runtime: selected_order_post_order_command_from_host(
            inputs.host(),
        ),
        relations_read_port: selected_relations_read_from_host(inputs.host()),
        relations_write_port: selected_relations_write_from_host(inputs.host()),
        brand_read_port: selected_brand_read_from_host(inputs.host()),
        brand_write_port: selected_brand_write_from_host(inputs.host()),
        bundles_read_port: selected_bundles_read_from_host(inputs.host()),
        bundles_write_port: selected_bundles_write_from_host(inputs.host()),
        pricing_write_port: selected_pricing_write_from_host(inputs.host()),
        // Embedded schemas that do not expose the filtered list can omit this
        // capability. The resolver itself fails closed; it never creates a provider.
        product_storefront_catalog_list_runtime: selected_product_list_from_host(inputs.host()),
        product_detail_read_port: selected_product_detail_from_host(inputs.host()),
        product_catalog_command_port,
        product_schema_write_port: selected_product_schema_write_from_host(inputs.host()),
        product_schema_read_port: selected_product_schema_read_from_host(inputs.host()),
        product_catalog_read_port: selected_product_read_from_host(inputs.host()),
        pricing_read_port: selected_pricing_read_from_host(inputs.host()),
        inventory_availability_port: selected_inventory_availability_from_host(inputs.host()),
        inventory_cancellation: selected_inventory_cancellation_from_host(inputs.host()),
        return_restock_port: selected_return_restock_from_host(inputs.host()),
    })
}

type SelectedCartStorefront = Arc<dyn CartStorefrontPort>;

pub(crate) fn selected_cart_storefront_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<SelectedCartStorefront> {
    host.shared_get::<Option<SelectedCartStorefront>>()
        .unwrap_or_else(|| host.shared_get::<SelectedCartStorefront>())
}

/// Mounted and embedded schemas use only the explicitly selected owner.
pub(crate) fn selected_cart_storefront_port(
    ctx: &Context<'_>,
) -> async_graphql::Result<SelectedCartStorefront> {
    let selected = if let Some(runtime) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        Some(runtime.cart_storefront_port.clone())
    } else if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        selected_cart_storefront_from_host(inputs.host())
    } else if let Some(selected) = ctx.data_opt::<Option<SelectedCartStorefront>>() {
        selected.clone()
    } else {
        ctx.data_opt::<SelectedCartStorefront>().cloned()
    };
    selected.ok_or_else(|| {
        async_graphql::Error::new("Cart is temporarily unavailable").extend_with(|_, extensions| {
            extensions.set("code", "CART_TEMPORARILY_UNAVAILABLE");
            extensions.set("retryable", true);
        })
    })
}

pub(crate) fn storefront_customer_context(
    ctx: &Context<'_>,
    tenant_id: uuid::Uuid,
    auth: &AuthContext,
) -> rustok_api::PortContext {
    let request = ctx.data_opt::<RequestContext>();
    let context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        auth.port_actor(),
        request.map(|r| r.locale.as_str()).unwrap_or("und"),
        request
            .map(|r| r.correlation_id.clone())
            .unwrap_or_else(|| format!("storefront-customer:{}", auth.user_id)),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    match request.and_then(|r| r.channel_slug.as_deref()) {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

/// The mounted Customer binding is authoritative. Detached schemas must supply their
/// own explicit host inputs; no resolver is allowed to instantiate embedded Customer.
pub(crate) async fn read_storefront_customer(
    ctx: &Context<'_>,
    context: rustok_api::PortContext,
    tenant_id: uuid::Uuid,
    auth: &AuthContext,
) -> Result<rustok_customer_ports::CustomerResponse, rustok_api::PortError> {
    if ctx
        .data_opt::<rustok_api::TenantContext>()
        .is_some_and(|t| t.id != tenant_id)
        || ctx.data_opt::<RequestContext>().is_some_and(|r| {
            r.tenant_id != tenant_id || r.user_id.is_some_and(|id| id != auth.user_id)
        })
    {
        return Err(rustok_api::PortError::forbidden(
            "customer.identity_scope_invalid",
            "Customer identity is not in the authenticated tenant",
        ));
    }
    let port = selected_customer_read_port(ctx);
    crate::storefront_customer::read_authenticated_customer(
        port.as_deref(),
        context,
        tenant_id,
        auth,
    )
    .await
}

pub(crate) fn selected_customer_read_port(
    ctx: &Context<'_>,
) -> Option<Arc<dyn rustok_customer_ports::CustomerReadPort>> {
    match ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        Some(runtime) => runtime.customer_read_port.clone(),
        None => ctx.data_opt::<GraphqlRuntimeInputs>().and_then(|inputs| {
            inputs.shared_get::<Arc<dyn rustok_customer_ports::CustomerReadPort>>()
        }),
    }
}

pub(crate) fn fulfillment_command_runtime_from_context(
    ctx: &Context<'_>,
) -> CommerceFulfillmentCommandRuntime {
    let runtime = ctx
        .data_opt::<CommerceGraphqlRuntimeData>()
        .map(CommerceGraphqlRuntimeData::fulfillment_command_runtime)
        .unwrap_or_else(|| CommerceFulfillmentCommandRuntime::from_detached_context(ctx));
    // Projection uses the selected Order command/read authority, not a request-local event bus.
    runtime.with_shipment_projection(order_shipment_projector_from_context(ctx))
}

pub(crate) fn selected_shipping_option_admin_command_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> ShippingOptionAdminCommandRuntime {
    type Write = Arc<dyn ShippingOptionAdminCommandPort>;
    if let Some(selected) = host.shared_get::<Option<Write>>() {
        return selected
            .map(|writer| {
                host.shared_get::<ShippingOptionAdminCommandRuntime>()
                    .filter(|runtime| Arc::ptr_eq(&runtime.command_port(), &writer))
                    .unwrap_or_else(|| {
                        ShippingOptionAdminCommandRuntime::from_module_writer(writer)
                    })
            })
            .unwrap_or_else(ShippingOptionAdminCommandRuntime::unavailable);
    }
    host.shared_get::<ShippingOptionAdminCommandBinding>()
        .and_then(|binding| binding.writer())
        .or_else(|| host.shared_get::<Write>())
        .map(ShippingOptionAdminCommandRuntime::from_module_writer)
        .or_else(|| host.shared_get::<ShippingOptionAdminCommandRuntime>())
        .unwrap_or_else(ShippingOptionAdminCommandRuntime::unavailable)
}

pub(crate) fn shipping_option_admin_command_runtime_from_context(
    ctx: &Context<'_>,
) -> ShippingOptionAdminCommandRuntime {
    type Write = Arc<dyn ShippingOptionAdminCommandPort>;
    if let Some(data) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return data.shipping_option_admin_command_runtime();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_shipping_option_admin_command_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<Write>>() {
        return selected
            .clone()
            .map(ShippingOptionAdminCommandRuntime::from_module_writer)
            .unwrap_or_else(ShippingOptionAdminCommandRuntime::unavailable);
    }
    ctx.data_opt::<ShippingOptionAdminCommandBinding>()
        .and_then(|binding| binding.writer())
        .or_else(|| ctx.data_opt::<Write>().cloned())
        .map(ShippingOptionAdminCommandRuntime::from_module_writer)
        .or_else(|| ctx.data_opt::<ShippingOptionAdminCommandRuntime>().cloned())
        .unwrap_or_else(ShippingOptionAdminCommandRuntime::unavailable)
}

fn shipment_projection_fulfillment_read_port(ctx: &Context<'_>) -> Arc<dyn FulfillmentReadPort> {
    fulfillment_lifecycle_read_runtime_from_context(ctx).fulfillment_read_port()
}

type OrderAdminCommand = Arc<dyn OrderAdminCommandPort>;

pub(crate) fn selected_order_admin_command_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> OrderAdminCommandRuntime {
    if let Some(selected) = host.shared_get::<Option<OrderAdminCommand>>() {
        return selected
            .map(OrderAdminCommandRuntime::new)
            .unwrap_or_else(OrderAdminCommandRuntime::unavailable);
    }
    host.shared_get::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.admin_commands())
        .or_else(|| host.shared_get::<OrderAdminCommand>())
        .map(OrderAdminCommandRuntime::new)
        .or_else(|| host.shared_get::<OrderAdminCommandRuntime>())
        .unwrap_or_else(OrderAdminCommandRuntime::unavailable)
}

fn raw_order_admin_runtime_from_context(ctx: &Context<'_>) -> OrderAdminCommandRuntime {
    if let Some(runtime) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return runtime.order_admin_command_runtime();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_order_admin_command_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<OrderAdminCommand>>() {
        return selected
            .clone()
            .map(OrderAdminCommandRuntime::new)
            .unwrap_or_else(OrderAdminCommandRuntime::unavailable);
    }
    ctx.data_opt::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.admin_commands())
        .or_else(|| ctx.data_opt::<OrderAdminCommand>().cloned())
        .map(OrderAdminCommandRuntime::new)
        .or_else(|| ctx.data_opt::<OrderAdminCommandRuntime>().cloned())
        .unwrap_or_else(OrderAdminCommandRuntime::unavailable)
}

type OrderPostOrderCommand = Arc<dyn OrderPostOrderCommandPort>;

pub(crate) fn selected_order_post_order_command_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> OrderPostOrderCommandRuntime {
    if let Some(selected) = host.shared_get::<Option<OrderPostOrderCommand>>() {
        return selected
            .map(OrderPostOrderCommandRuntime::new)
            .unwrap_or_else(OrderPostOrderCommandRuntime::unavailable);
    }
    host.shared_get::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.post_order_commands())
        .or_else(|| host.shared_get::<OrderPostOrderCommand>())
        .map(OrderPostOrderCommandRuntime::new)
        .or_else(|| host.shared_get::<OrderPostOrderCommandRuntime>())
        .unwrap_or_else(OrderPostOrderCommandRuntime::unavailable)
}

pub(crate) fn order_post_order_command_runtime_from_context(
    ctx: &Context<'_>,
) -> OrderPostOrderCommandRuntime {
    if let Some(runtime) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return runtime.order_post_order_command_runtime();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_order_post_order_command_from_host(inputs.host());
    }
    if let Some(selected) = ctx.data_opt::<Option<OrderPostOrderCommand>>() {
        return selected
            .clone()
            .map(OrderPostOrderCommandRuntime::new)
            .unwrap_or_else(OrderPostOrderCommandRuntime::unavailable);
    }
    ctx.data_opt::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.post_order_commands())
        .or_else(|| ctx.data_opt::<OrderPostOrderCommand>().cloned())
        .map(OrderPostOrderCommandRuntime::new)
        .or_else(|| ctx.data_opt::<OrderPostOrderCommandRuntime>().cloned())
        .unwrap_or_else(OrderPostOrderCommandRuntime::unavailable)
}

fn order_shipment_projector_from_context(ctx: &Context<'_>) -> crate::OrderShipmentProjector {
    let order_reads = order_read_runtime_from_context(ctx);
    crate::OrderShipmentProjector::new(
        order_reads.order_read_port(),
        raw_order_admin_runtime_from_context(ctx).command_port(),
        shipment_projection_fulfillment_read_port(ctx),
    )
}

pub(crate) fn order_admin_command_runtime_from_context(
    ctx: &Context<'_>,
    db: DatabaseConnection,
) -> OrderAdminCommandRuntime {
    let reads = shipment_projection_fulfillment_read_port(ctx);
    let commands = fulfillment_command_runtime_from_context(ctx).lifecycle_command_port();
    let payment_reads = payment_read_runtime_from_context(ctx);
    let payment_commands = payment_command_runtime_from_context(ctx);
    let cancellation_orchestrator = crate::OrderCancellationOrchestrator::new(
        db.clone(),
        selected_order_cancellation_from_context(ctx),
        reads,
        commands,
        payment_reads.admin_read_port(),
        payment_commands.collection_command_port(),
        payment_commands.refund_command_port(),
        selected_inventory_cancellation_from_context(ctx),
    );
    crate::orchestrated_order_admin_command_runtime(
        raw_order_admin_runtime_from_context(ctx),
        cancellation_orchestrator,
        order_shipment_projector_from_context(ctx),
    )
}

pub(crate) fn manual_fulfillment_owner_orchestration_from_context(
    ctx: &Context<'_>,
) -> Option<crate::services::AdminManualFulfillmentOrchestrationService> {
    if let Some(runtime) = ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        return Some(
            crate::services::AdminManualFulfillmentOrchestrationService::new(
                runtime.order_read_runtime().order_read_port(),
                runtime
                    .fulfillment_lifecycle_read_runtime()
                    .fulfillment_read_port(),
                runtime
                    .shipping_option_read_runtime()
                    .shipping_option_read_port(),
                runtime.fulfillment_command_runtime().create_command_port(),
            ),
        );
    }
    let order_reads = order_read_runtime_from_context(ctx).selected_order_read_port()?;
    Some(
        crate::services::AdminManualFulfillmentOrchestrationService::new(
            order_reads,
            fulfillment_lifecycle_read_runtime_from_context(ctx).fulfillment_read_port(),
            shipping_option_read_runtime_from_context(ctx).shipping_option_read_port(),
            CommerceFulfillmentCommandRuntime::from_detached_context(ctx).create_command_port(),
        ),
    )
}

pub(crate) fn return_decision_owner_orchestration_from_context(
    ctx: &Context<'_>,
) -> crate::ReturnDecisionOwnerOrchestrationService {
    match ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        Some(runtime) => crate::ReturnDecisionOwnerOrchestrationService::new(
            runtime.order_post_order_command_runtime().command_port(),
            runtime.payment_read_runtime().admin_read_port(),
            runtime.payment_command_runtime().refund_command_port(),
            runtime
                .fulfillment_lifecycle_read_runtime()
                .fulfillment_read_port(),
        )
        .with_order_read_port(runtime.order_read_runtime().order_read_port()),
        None => {
            let order_runtime = order_post_order_command_runtime_from_context(ctx);
            let payment_runtime = payment_read_runtime_from_context(ctx);
            crate::ReturnDecisionOwnerOrchestrationService::new(
                order_runtime.command_port(),
                payment_runtime.admin_read_port(),
                payment_command_runtime_from_context(ctx).refund_command_port(),
                shipment_projection_fulfillment_read_port(ctx),
            )
            .with_order_read_port(order_read_runtime_from_context(ctx).order_read_port())
        }
    }
}

/// Compose the Commerce-owned order-change executor exclusively from serving host selections.
pub fn selected_order_change_orchestration_from_host(
    host: &rustok_api::HostRuntimeContext,
) -> Option<crate::OrderChangeOrchestrationService> {
    let order_read = selected_order_read_runtime_from_host(host)?.selected_order_read_port()?;
    let order_write = selected_order_post_order_command_from_host(host).selected_command_port()?;
    let payment_read = selected_payment_read_runtime_from_host(host)?;
    let payment_write = selected_payment_command_runtime_from_host(host)?;
    Some(crate::OrderChangeOrchestrationService::from_order_ports(
        order_read,
        order_write,
        payment_read.admin_read_port(),
        payment_write.refund_command_port(),
    ))
}

pub(crate) fn order_change_orchestration_from_context(
    ctx: &Context<'_>,
) -> crate::OrderChangeOrchestrationService {
    match ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        Some(runtime) => crate::OrderChangeOrchestrationService::from_order_ports(
            runtime.order_read_runtime().order_read_port(),
            runtime.order_post_order_command_runtime().command_port(),
            runtime.payment_read_runtime().admin_read_port(),
            runtime.payment_command_runtime().refund_command_port(),
        ),
        None => crate::OrderChangeOrchestrationService::from_order_ports(
            order_read_runtime_from_context(ctx).order_read_port(),
            order_post_order_command_runtime_from_context(ctx).command_port(),
            payment_read_runtime_from_context(ctx).admin_read_port(),
            payment_command_runtime_from_context(ctx).refund_command_port(),
        ),
    }
}

pub(crate) fn return_completion_orchestration_from_context(
    ctx: &Context<'_>,
    db: DatabaseConnection,
) -> crate::ReturnCompletionOrchestrationService {
    match ctx.data_opt::<CommerceGraphqlRuntimeData>() {
        Some(runtime) => crate::ReturnCompletionOrchestrationService::new(
            db,
            runtime.order_read_runtime().order_read_port(),
            runtime.order_post_order_command_runtime().command_port(),
            runtime.payment_read_runtime().admin_read_port(),
            runtime.payment_command_runtime().refund_command_port(),
            selected_return_restock_from_context(ctx),
        ),
        None => {
            let order_read_runtime = order_read_runtime_from_context(ctx);
            let order_command_runtime = order_post_order_command_runtime_from_context(ctx);
            let payment_read_runtime = payment_read_runtime_from_context(ctx);
            let payment_command_runtime = payment_command_runtime_from_context(ctx);
            crate::ReturnCompletionOrchestrationService::new(
                db,
                order_read_runtime.order_read_port(),
                order_command_runtime.command_port(),
                payment_read_runtime.admin_read_port(),
                payment_command_runtime.refund_command_port(),
                selected_return_restock_from_context(ctx),
            )
        }
    }
}

#[cfg(test)]
mod product_port_selection_tests {
    use super::*;
    use rustok_product_ports::{
        ProductCatalogCommandPort, ProductCatalogReadPort, ProductCatalogSchemaReadPort,
        ProductCatalogSchemaWritePort,
    };

    #[tokio::test]
    async fn order_command_selection_preserves_both_explicit_withdrawals() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let admin = rustok_order::in_process_order_admin_command_port_with_runtime(
            db.clone(),
            events.clone(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        );
        let post = rustok_order::in_process_order_post_order_command_port(db.clone(), events);
        let mut binding = rustok_order_ports::OrderCommerceBinding::default();
        binding.register_admin_commands(admin.clone()).unwrap();
        binding.register_post_order_commands(post.clone()).unwrap();
        let host = rustok_api::HostRuntimeContext::new(db)
            .with_shared_value(binding)
            .with_shared_value(admin.clone())
            .with_shared_value(post.clone());
        assert!(Arc::ptr_eq(
            &selected_order_admin_command_from_host(&host).command_port(),
            &admin
        ));
        assert!(Arc::ptr_eq(
            &selected_order_post_order_command_from_host(&host).command_port(),
            &post
        ));
        let withheld = host
            .with_shared_value(None::<OrderAdminCommand>)
            .with_shared_value(None::<OrderPostOrderCommand>);
        assert!(
            selected_order_admin_command_from_host(&withheld)
                .selected_command_port()
                .is_none()
        );
        assert!(
            selected_order_post_order_command_from_host(&withheld)
                .selected_command_port()
                .is_none()
        );
    }

    #[tokio::test]
    async fn order_cancellation_selection_preserves_explicit_withdrawal() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let port: OrderCancellation = rustok_order::in_process_order_cancellation_transaction_port(
            db.clone(),
            rustok_test_utils::mock_non_durable_event_bus(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        );
        let host = rustok_api::HostRuntimeContext::new(db).with_shared_value(port.clone());
        assert!(Arc::ptr_eq(
            &port,
            &selected_order_cancellation_from_host(&host).unwrap()
        ));
        let withheld = host.with_shared_value(None::<OrderCancellation>);
        assert!(selected_order_cancellation_from_host(&withheld).is_none());
    }

    #[tokio::test]
    async fn checkout_fulfillment_selection_is_not_replaced_by_stale_bare_binding() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let port = rustok_fulfillment::in_process_checkout_fulfillment_execution_port(db.clone());
        let mut binding = rustok_fulfillment_ports::CheckoutFulfillmentExecutionBinding::default();
        binding.register(port.clone()).unwrap();
        let host = rustok_api::HostRuntimeContext::new(db)
            .with_shared_value(binding)
            .with_shared_value(port.clone());
        assert!(Arc::ptr_eq(
            &selected_checkout_fulfillment_from_host(&host).unwrap(),
            &port
        ));
        let withheld = host.with_shared_value(None::<CheckoutFulfillmentPort>);
        assert!(selected_checkout_fulfillment_from_host(&withheld).is_none());
        let storefront = crate::storefront_checkout_runtime::StorefrontCheckoutRuntime::from_host_shipping_option_reader(&withheld, events);
        assert!(storefront.selected_fulfillment_execution_port().is_none());
    }

    #[tokio::test]
    async fn checkout_order_lifecycle_selection_keeps_identity_and_commands_together() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let bundle = rustok_order::in_process_checkout_order_lifecycle_binding(
            db.clone(),
            events.clone(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        );
        let mut binding = rustok_order_ports::OrderCommerceBinding::default();
        binding
            .register_checkout_order_lifecycle(bundle.clone())
            .unwrap();
        assert!(
            binding
                .register_checkout_order_lifecycle(bundle.clone())
                .is_err()
        );
        let host = rustok_api::HostRuntimeContext::new(db)
            .with_shared_value(binding)
            .with_shared_value(bundle.clone());
        let chosen = selected_checkout_order_lifecycle_from_host(&host).unwrap();
        assert!(Arc::ptr_eq(&chosen.identity(), &bundle.identity()));
        assert!(Arc::ptr_eq(&chosen.commands(), &bundle.commands()));
        let withheld = host.with_shared_value(None::<CheckoutOrderLifecycle>);
        assert!(selected_checkout_order_lifecycle_from_host(&withheld).is_none());
        let storefront = crate::storefront_checkout_runtime::StorefrontCheckoutRuntime::from_host_shipping_option_reader(&withheld, events);
        assert!(storefront.selected_checkout_order_lifecycle().is_none());
    }

    #[tokio::test]
    async fn checkout_order_projection_selection_does_not_fall_back_to_bare_binding() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let port = rustok_order::in_process_checkout_order_projection_read_port(
            db.clone(),
            events.clone(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        );
        let mut binding = rustok_order_ports::OrderCommerceBinding::default();
        binding
            .register_checkout_order_projection(port.clone())
            .unwrap();
        assert!(
            binding
                .register_checkout_order_projection(port.clone())
                .is_err()
        );
        let host = rustok_api::HostRuntimeContext::new(db)
            .with_shared_value(binding)
            .with_shared_value(port.clone());
        assert!(Arc::ptr_eq(
            &selected_checkout_order_projection_from_host(&host).unwrap(),
            &port
        ));
        let withheld = host.with_shared_value(None::<CheckoutOrderProjectionPort>);
        assert!(selected_checkout_order_projection_from_host(&withheld).is_none());
        let storefront = crate::storefront_checkout_runtime::StorefrontCheckoutRuntime::from_host_shipping_option_reader(&withheld, events);
        assert!(storefront.selected_checkout_order_projection().is_none());
    }

    #[tokio::test]
    async fn checkout_order_settlement_selection_is_not_replaced_by_stale_bare_binding() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let port = rustok_order::in_process_checkout_order_payment_settlement_port(
            db.clone(),
            events.clone(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        );
        let mut binding = rustok_order_ports::OrderCommerceBinding::default();
        binding
            .register_checkout_payment_settlement(port.clone())
            .unwrap();
        assert!(
            binding
                .register_checkout_payment_settlement(port.clone())
                .is_err()
        );
        let host = rustok_api::HostRuntimeContext::new(db)
            .with_shared_value(binding)
            .with_shared_value(port.clone());
        assert!(Arc::ptr_eq(
            &selected_checkout_order_settlement_from_host(&host).unwrap(),
            &port
        ));
        let withheld = host.with_shared_value(None::<CheckoutOrderSettlementPort>);
        assert!(selected_checkout_order_settlement_from_host(&withheld).is_none());
        let storefront = crate::storefront_checkout_runtime::StorefrontCheckoutRuntime::from_host_shipping_option_reader(&withheld, events);
        assert!(storefront.selected_checkout_order_settlement().is_none());
    }

    #[tokio::test]
    async fn selected_payment_checkout_capabilities_are_independent_and_withdrawal_wins() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let execution = rustok_payment::in_process_checkout_payment_execution_port(
            db.clone(),
            crate::checkout_execution_admission_port(db.clone()),
        );
        let compensation =
            rustok_payment::in_process_checkout_payment_compensation_port(db.clone());
        let mut binding = rustok_payment_ports::PaymentCommerceBinding::default();
        binding
            .register_checkout_execution(execution.clone())
            .unwrap();
        binding
            .register_checkout_compensation(compensation.clone())
            .unwrap();
        assert!(
            binding
                .register_checkout_execution(execution.clone())
                .is_err()
        );
        let host = rustok_api::HostRuntimeContext::new(db)
            .with_shared_value(binding)
            .with_shared_value(execution.clone())
            .with_shared_value(compensation.clone());
        assert!(Arc::ptr_eq(
            &selected_checkout_payment_execution_from_host(&host).unwrap(),
            &execution
        ));
        let withheld = host.with_shared_value(None::<SelectedPaymentExecution>);
        let storefront = crate::storefront_checkout_runtime::StorefrontCheckoutRuntime::from_host_shipping_option_reader(&withheld, events);
        assert!(storefront.selected_payment_execution_port().is_none());
        assert!(Arc::ptr_eq(
            &storefront.selected_payment_compensation_port().unwrap(),
            &compensation
        ));
    }

    #[tokio::test]
    async fn checkout_inventory_pair_is_selected_or_withdrawn_as_one_binding() {
        use rustok_inventory_ports::{InventoryCheckoutPorts, InventoryReservationPort};
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let inventory = rustok_inventory::in_process_inventory_checkout_ports(
            crate::services::context::embedded_inventory_product_reference(&db),
            db.clone(),
            events.clone(),
        );
        let host =
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(inventory.clone());
        let selected = selected_checkout_inventory_from_host(&host).unwrap();
        assert!(Arc::ptr_eq(
            &selected.availability_port(),
            &inventory.availability_port()
        ));
        assert!(Arc::ptr_eq(
            &selected.reservation_port(),
            &inventory.reservation_port()
        ));
        let withheld = host.with_shared_value(None::<InventoryCheckoutPorts>);
        assert!(selected_checkout_inventory_from_host(&withheld).is_none());
        assert!(selected_inventory_availability_from_host(&withheld).is_none());
        let storefront = crate::storefront_checkout_runtime::StorefrontCheckoutRuntime::from_host_shipping_option_reader(
            &withheld, events.clone(),
        ).with_host_checkout_inventory(&withheld);
        assert!(storefront.selected_checkout_inventory().is_none());
        let read_only = withheld.with_shared_value(Some(inventory.availability_port()));
        assert!(selected_checkout_inventory_from_host(&read_only).is_none());
        assert!(Arc::ptr_eq(
            &selected_inventory_availability_from_host(&read_only).unwrap(),
            &inventory.availability_port(),
        ));
        let explicit = rustok_api::HostRuntimeContext::new(db)
            .with_shared_value(Some(inventory.clone()))
            .with_shared_value(None::<Arc<dyn InventoryReservationPort>>);
        assert!(selected_checkout_inventory_from_host(&explicit).is_some());
        assert!(selected_inventory_availability_from_host(&explicit).is_none());
    }

    #[tokio::test]
    async fn shipment_selection_requires_one_native_preparation_and_movement_binding() {
        type Shipment =
            rustok_inventory_ports::InventoryShipmentNativePort<sea_orm::DatabaseTransaction>;
        type Preparation = Arc<dyn rustok_inventory_ports::InventoryShipmentPreparationPort>;
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let reference = crate::services::context::embedded_inventory_transaction_reference();
        let reader: Preparation = Arc::new(
            rustok_inventory::shipment_stock::InventoryShipmentRuntime::in_process(
                reference.clone(),
                db.clone(),
                events.clone(),
            ),
        );
        let host = rustok_api::HostRuntimeContext::new(db.clone())
            .with_shared_value(reference.clone())
            .with_shared_value(reader);
        assert!(selected_inventory_shipment_from_host(&host).is_none());
        let selected = rustok_inventory::shipment_stock::in_process_inventory_shipment_port(
            reference, db, events,
        );
        let host = host.with_shared_value(selected.clone());
        assert!(Arc::ptr_eq(
            &selected_inventory_shipment_from_host(&host).unwrap(),
            &selected
        ));
        let host = host.with_shared_value(None::<Shipment>);
        assert!(selected_inventory_shipment_from_host(&host).is_none());
        let host = host.with_shared_value(Some(selected.clone()));
        assert!(Arc::ptr_eq(
            &selected_inventory_shipment_from_host(&host).unwrap(),
            &selected
        ));
    }

    #[tokio::test]
    async fn return_restock_selection_never_reconstructs_inventory_from_product_reference() {
        type Restock = Arc<dyn rustok_inventory_ports::InventoryReturnRestockPort>;
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let reference = crate::services::context::embedded_inventory_transaction_reference();
        let host =
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(reference.clone());
        assert!(selected_return_restock_from_host(&host).is_none());
        let restock = rustok_inventory::return_restock::in_process_return_restock_port(
            reference,
            db.clone(),
            events.clone(),
        );
        assert!(restock.supports_tracked_restock());
        let host = host.with_shared_value(restock.clone());
        assert!(Arc::ptr_eq(
            &selected_return_restock_from_host(&host).unwrap(),
            &restock
        ));
        let host = host.with_shared_value(None::<Restock>);
        assert!(selected_return_restock_from_host(&host).is_none());
        let limited = rustok_inventory::return_restock::in_process_return_restock_port(
            rustok_inventory::InventoryProductAvailabilityRuntime::default(),
            db,
            events,
        );
        assert!(!limited.supports_tracked_restock());
        let host = host.with_shared_value(Some(limited.clone()));
        assert!(Arc::ptr_eq(
            &selected_return_restock_from_host(&host).unwrap(),
            &limited
        ));
    }

    #[tokio::test]
    async fn inventory_cancellation_is_selected_and_explicit_withdrawal_is_authoritative() {
        type Cancellation = rustok_inventory_ports::InventoryCheckoutCancellationNativePort<
            sea_orm::DatabaseTransaction,
        >;
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let reference = crate::services::context::embedded_inventory_transaction_reference();
        let host = rustok_api::HostRuntimeContext::new(db).with_shared_value(reference.clone());
        assert!(selected_inventory_cancellation_from_host(&host).is_none());
        let port =
            rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                reference,
                rustok_test_utils::mock_non_durable_event_bus(),
            );
        let host = host.with_shared_value(port.clone());
        assert!(Arc::ptr_eq(
            &selected_inventory_cancellation_from_host(&host).unwrap(),
            &port
        ));
        assert!(port.supports_tracked_cancellation());
        let host = host.with_shared_value(None::<Cancellation>);
        assert!(selected_inventory_cancellation_from_host(&host).is_none());
    }

    #[tokio::test]
    async fn pure_product_bindings_are_authoritative_over_legacy_runtime() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let read = ProductCatalogReadRuntime::in_process(db.clone(), events.clone());
        let command = ProductCatalogCommandRuntime::in_process(db.clone(), events.clone());
        let pricing = rustok_pricing::in_process_pricing_read_port(
            db.clone(),
            events.clone(),
            read.clone(),
            native_pricing_channel_runtime(db.clone()),
            Some(rustok_region::in_process_region_read_port(db.clone())),
        );
        let pricing_write = rustok_pricing::in_process_pricing_write_port(
            db.clone(),
            events.clone(),
            read.clone(),
            native_pricing_channel_runtime(db.clone()),
        );
        let inventory = rustok_inventory::in_process_inventory_checkout_ports(
            crate::services::context::embedded_inventory_product_reference(&db),
            db.clone(),
            events.clone(),
        );
        let host = rustok_api::HostRuntimeContext::new(db.clone())
            .with_shared_value(read.clone())
            .with_shared_value(command.clone())
            .with_shared_value(pricing.clone())
            .with_shared_value(pricing_write.clone())
            .with_shared_value(inventory.clone());
        assert!(selected_product_detail_from_host(&host).is_none());
        assert!(selected_product_http_from_host(&host).is_none());
        assert!(selected_product_read_from_host(&host).is_none());
        assert!(selected_product_command_from_host(&host).is_none());
        let host = host
            .with_shared_value(read.read_port())
            .with_shared_value(command.command_port())
            .with_shared_value(read.storefront_detail_read_port())
            .with_shared_value(read.storefront_http_read_port().unwrap())
            .with_shared_value(read.schema_read_port().unwrap())
            .with_shared_value(command.schema_write_port().unwrap());
        assert!(selected_product_detail_from_host(&host).is_some());
        assert!(selected_product_http_from_host(&host).is_some());
        assert!(Arc::ptr_eq(
            &pricing,
            &selected_pricing_read_from_host(&host).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &pricing_write,
            &selected_pricing_write_from_host(&host).unwrap()
        ));
        assert!(selected_inventory_availability_from_host(&host).is_some());
        assert!(selected_product_read_from_host(&host).is_some());
        assert!(selected_product_command_from_host(&host).is_some());
        assert!(selected_product_schema_read_from_host(&host).is_some());
        assert!(selected_product_schema_write_from_host(&host).is_some());
        let absent = host
            .with_shared_value(None::<Arc<dyn ProductCatalogReadPort>>)
            .with_shared_value(None::<Arc<dyn ProductCatalogCommandPort>>)
            .with_shared_value(None::<Arc<dyn ProductCatalogSchemaReadPort>>)
            .with_shared_value(None::<Arc<dyn ProductCatalogSchemaWritePort>>)
            .with_shared_value(
                None::<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>,
            )
            .with_shared_value(None::<Arc<dyn rustok_product_ports::ProductStorefrontHttpReadPort>>)
            .with_shared_value(None::<Arc<dyn rustok_pricing_ports::PricingReadPort>>)
            .with_shared_value(None::<Arc<dyn rustok_pricing_ports::PricingWritePort>>)
            .with_shared_value(None::<Arc<dyn rustok_inventory_ports::InventoryReservationPort>>);
        assert!(selected_product_detail_from_host(&absent).is_none());
        assert!(selected_product_http_from_host(&absent).is_none());
        assert!(selected_pricing_read_from_host(&absent).is_none());
        assert!(selected_pricing_write_from_host(&absent).is_none());
        assert!(selected_inventory_availability_from_host(&absent).is_none());
        assert!(selected_product_read_from_host(&absent).is_none());
        assert!(selected_product_command_from_host(&absent).is_none());
        assert!(selected_product_schema_read_from_host(&absent).is_none());
        assert!(selected_product_schema_write_from_host(&absent).is_none());
        assert!(crate::storefront_checkout_runtime::StorefrontCheckoutRuntime::from_host_shipping_option_reader(&absent, events.clone()).selected_product_catalog_read_port().is_none());

        let read_port = read.read_port();
        let command_port = command.command_port();
        let schema_read = read.schema_read_port().unwrap();
        let schema_write = command.schema_write_port().unwrap();
        let detail = read.storefront_detail_read_port();
        let availability = inventory.availability_port();
        let pure = rustok_api::HostRuntimeContext::new(db)
            .with_shared_value(Some(detail.clone()))
            .with_shared_value(Some(pricing.clone()))
            .with_shared_value(Some(pricing_write.clone()))
            .with_shared_value(Some(availability.clone()))
            .with_shared_value(Some(read_port.clone()))
            .with_shared_value(Some(command_port.clone()))
            .with_shared_value(Some(schema_read.clone()))
            .with_shared_value(Some(schema_write.clone()));
        assert!(Arc::ptr_eq(
            &read_port,
            &selected_product_read_from_host(&pure).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &detail,
            &selected_product_detail_from_host(&pure).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &pricing,
            &selected_pricing_read_from_host(&pure).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &pricing_write,
            &selected_pricing_write_from_host(&pure).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &availability,
            &selected_inventory_availability_from_host(&pure).unwrap()
        ));

        assert!(Arc::ptr_eq(
            &command_port,
            &selected_product_command_from_host(&pure).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &schema_read,
            &selected_product_schema_read_from_host(&pure).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &schema_write,
            &selected_product_schema_write_from_host(&pure).unwrap()
        ));
        let checkout = crate::storefront_checkout_runtime::StorefrontCheckoutRuntime::from_host_shipping_option_reader(&pure, events);
        assert!(Arc::ptr_eq(
            &read_port,
            &checkout.selected_product_catalog_read_port().unwrap()
        ));
    }
}
