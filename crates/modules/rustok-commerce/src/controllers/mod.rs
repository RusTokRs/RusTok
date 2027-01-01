pub mod admin;
#[path = "admin/checkout_operations.rs"]
pub(crate) mod checkout_operations;
mod common;
#[cfg(feature = "marketplace-financial")]
pub(crate) mod marketplace_financial;
#[cfg(feature = "marketplace-financial")]
pub(crate) mod marketplace_reversal_financial;
pub mod products;
pub(crate) mod reconciliation;
pub(crate) mod return_completion_operations;
pub mod store;

use rustok_api::HostRuntimeContext;
use rustok_cart_ports::CartStorefrontPort;
use rustok_core::events::TransactionalEventBus;
#[cfg(test)]
use rustok_fulfillment::providers::FulfillmentProviderRegistry;
#[cfg(test)]
use rustok_payment::providers::PaymentProviderRegistry;
use sea_orm::DatabaseConnection;

#[cfg(test)]
use crate::services::checkout_execution_admission_port;

#[derive(Clone)]
pub struct CommerceHttpRuntime {
    db: DatabaseConnection,
    checkout_order_lifecycle: Option<rustok_order_ports::CheckoutOrderLifecycleBinding>,
    cart_storefront_port: std::sync::Arc<dyn CartStorefrontPort>,
    customer_read_port: Option<std::sync::Arc<dyn rustok_customer_ports::CustomerReadPort>>,
    pricing_read_port: Option<std::sync::Arc<dyn rustok_pricing_ports::PricingReadPort>>,
    inventory_availability_port:
        Option<std::sync::Arc<dyn rustok_inventory_ports::InventoryReservationPort>>,
    channel_locales: Option<rustok_channel_ports::SharedChannelLocalePolicyPort>,
    region_read_port: Option<std::sync::Arc<dyn rustok_region_ports::RegionReadPort>>,
    checkout_inventory: Option<rustok_inventory_ports::InventoryCheckoutPorts>,
    fulfillment_execution_port:
        Option<std::sync::Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>>,
    return_restock_port:
        Option<std::sync::Arc<dyn rustok_inventory_ports::InventoryReturnRestockPort>>,
    checkout_order_projection:
        Option<std::sync::Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>>,
    checkout_order_settlement:
        Option<std::sync::Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>>,
    order_compensation_port:
        Option<std::sync::Arc<dyn rustok_order_ports::CheckoutOrderCompensationPort>>,
    payment_admission_fence: Option<crate::CheckoutPaymentAdmissionFence>,
    cart_transaction: Option<crate::CheckoutCartTransaction>,
    cart_checkout_admission:
        Option<std::sync::Arc<dyn rustok_cart_ports::StorefrontCheckoutAdmissionPort>>,
    payment_compensation_port:
        Option<std::sync::Arc<dyn rustok_payment_ports::CheckoutPaymentCompensationPort>>,
    payment_execution_port:
        Option<std::sync::Arc<dyn rustok_payment_ports::CheckoutPaymentExecutionPort>>,
    stored_channel_admission:
        Option<std::sync::Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    event_bus: TransactionalEventBus,
    #[cfg(test)]
    fulfillment_provider_registry: FulfillmentProviderRegistry,
    shipping_option_read_runtime: crate::graphql_runtime::CommerceShippingOptionReadRuntime,
    shipping_option_admin_command_runtime:
        rustok_fulfillment_ports::ShippingOptionAdminCommandRuntime,
    fulfillment_lifecycle_read_runtime:
        crate::graphql_runtime::CommerceFulfillmentLifecycleReadRuntime,
    fulfillment_admin_command_runtime: rustok_fulfillment_ports::FulfillmentAdminCommandRuntime,
    fulfillment_admin_create_command_runtime:
        rustok_fulfillment_ports::FulfillmentAdminCreateCommandRuntime,
    order_read_runtime: crate::graphql_runtime::CommerceOrderReadRuntime,
    #[cfg(test)]
    shipment_projector: crate::OrderShipmentProjector,
    order_admin_command_runtime: rustok_order_ports::OrderAdminCommandRuntime,
    order_post_order_command_runtime: rustok_order_ports::OrderPostOrderCommandRuntime,
    payment_order_read_runtime: rustok_payment_ports::PaymentOrderReadRuntime,
    payment_cart_read_runtime: rustok_payment_ports::PaymentCartReadRuntime,
    payment_collection_runtime: rustok_payment_ports::PaymentCollectionRuntime,
    payment_admin_read_runtime: rustok_payment_ports::PaymentAdminReadRuntime,
    payment_admin_collection_command_runtime:
        rustok_payment_ports::PaymentAdminCollectionCommandRuntime,
    payment_admin_refund_command_runtime: rustok_payment_ports::PaymentAdminRefundCommandRuntime,
    product_detail_read_port:
        Option<std::sync::Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>,
    product_http_read_port:
        Option<std::sync::Arc<dyn rustok_product_ports::ProductStorefrontHttpReadPort>>,
    selected_product_catalog_read_port:
        Option<std::sync::Arc<dyn rustok_product_ports::ProductCatalogReadPort>>,
    selected_product_catalog_command_port:
        Option<std::sync::Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>,
    product_media_maintenance_port:
        Option<std::sync::Arc<dyn rustok_product_ports::ProductMediaMaintenancePort>>,
    #[cfg(feature = "marketplace-financial")]
    marketplace_financial_runtime: crate::MarketplaceFinancialRuntime,
}

impl CommerceHttpRuntime {
    #[cfg(test)]
    pub fn in_process(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        let inventory_reference =
            crate::services::context::embedded_inventory_transaction_reference();
        let inventory_cancellation = Some(
            rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                inventory_reference.clone(),
                event_bus.clone(),
            ),
        );
        let payment_provider_registry = PaymentProviderRegistry::with_manual_provider();
        let fulfillment_provider_registry = FulfillmentProviderRegistry::with_manual_provider();
        let shipping_option_read_runtime =
            crate::graphql_runtime::CommerceShippingOptionReadRuntime::new(
                rustok_fulfillment::in_process_shipping_option_read_port(db.clone()),
                rustok_fulfillment::in_process_shipping_option_admin_read_port(db.clone()),
            );
        let shipping_option_admin_command_runtime =
            rustok_fulfillment_ports::ShippingOptionAdminCommandRuntime::new(
                rustok_fulfillment::in_process_shipping_option_admin_command_port(db.clone()),
            );
        let fulfillment_lifecycle_read_runtime =
            crate::graphql_runtime::CommerceFulfillmentLifecycleReadRuntime::new(
                rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
            );
        let order_read_runtime = crate::graphql_runtime::CommerceOrderReadRuntime::new(
            rustok_order::in_process_order_read_port(db.clone(), event_bus.clone()),
        );
        let owner_order_commands = rustok_order_ports::OrderAdminCommandRuntime::new(
            rustok_order::in_process_order_admin_command_port_with_runtime(
                db.clone(),
                event_bus.clone(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                )),
            ),
        );
        let shipment_projector = crate::OrderShipmentProjector::new(
            order_read_runtime.order_read_port(),
            owner_order_commands.command_port(),
            fulfillment_lifecycle_read_runtime.fulfillment_read_port(),
        );
        let fulfillment_admin_command_runtime = crate::projecting_fulfillment_admin_command_runtime(
            rustok_fulfillment_ports::FulfillmentAdminCommandRuntime::new(
                rustok_fulfillment::in_process_fulfillment_admin_command_port_with_shipment_stock(
                    db.clone(),
                    fulfillment_provider_registry.clone(),
                    crate::inventory_shipment_stock_port(
                        order_read_runtime.order_read_port(),
                        Some(
                            rustok_inventory::shipment_stock::in_process_inventory_shipment_port(
                                inventory_reference.clone(),
                                db.clone(),
                                event_bus.clone(),
                            ),
                        ),
                    ),
                ),
            ),
            shipment_projector.clone(),
        );
        let fulfillment_admin_create_command_runtime =
            rustok_fulfillment_ports::FulfillmentAdminCreateCommandRuntime::new(
                rustok_fulfillment::in_process_fulfillment_admin_create_command_port(
                    db.clone(),
                    fulfillment_provider_registry.clone(),
                ),
            );

        let order_post_order_command_runtime =
            rustok_order_ports::OrderPostOrderCommandRuntime::new(
                rustok_order::in_process_order_post_order_command_port(
                    db.clone(),
                    event_bus.clone(),
                ),
            );
        let payment_order_read_runtime = rustok_payment_ports::PaymentOrderReadRuntime::new(
            rustok_payment::in_process_payment_order_read_port(db.clone()),
        );
        let payment_cart_read_runtime = rustok_payment_ports::PaymentCartReadRuntime::new(
            rustok_payment::in_process_payment_cart_read_port(db.clone()),
        );
        let payment_collection_runtime = rustok_payment_ports::PaymentCollectionRuntime::new(
            rustok_payment::in_process_payment_collection_port(db.clone()),
        );
        let payment_admin_read_runtime = rustok_payment_ports::PaymentAdminReadRuntime::new(
            rustok_payment::in_process_payment_admin_read_port(db.clone()),
        );
        let payment_admin_collection_command_runtime =
            rustok_payment_ports::PaymentAdminCollectionCommandRuntime::new(
                rustok_payment::in_process_payment_admin_collection_command_port(
                    db.clone(),
                    payment_provider_registry.clone(),
                    checkout_execution_admission_port(db.clone()),
                ),
            );
        let payment_admin_refund_command_runtime =
            rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
                rustok_payment::in_process_payment_admin_refund_command_port(
                    db.clone(),
                    payment_provider_registry.clone(),
                ),
            );
        let order_admin_command_runtime = crate::orchestrated_order_admin_command_runtime(
            owner_order_commands,
            crate::OrderCancellationOrchestrator::new(
                db.clone(),
                Some(
                    rustok_order::in_process_order_cancellation_transaction_port(
                        db.clone(),
                        event_bus.clone(),
                        Some(rustok_order::OrderServiceRuntime::new(
                            None,
                            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                        )),
                    ),
                ),
                fulfillment_lifecycle_read_runtime.fulfillment_read_port(),
                fulfillment_admin_command_runtime.command_port(),
                payment_admin_read_runtime.read_port(),
                payment_admin_collection_command_runtime.command_port(),
                payment_admin_refund_command_runtime.command_port(),
                inventory_cancellation.clone(),
            ),
            shipment_projector.clone(),
        );
        let product_pricing = rustok_pricing::in_process_product_pricing_port(
            Some(rustok_product::in_process_product_variant_pricing_reference_port()),
            event_bus.clone(),
            crate::graphql_runtime::native_pricing_channel_runtime(db.clone()),
        );
        let product_catalog_read_runtime =
            rustok_product::ProductCatalogReadRuntime::in_process_with_pricing(
                db.clone(),
                event_bus.clone(),
                Some(product_pricing.clone()),
            );
        let product_catalog_command_runtime =
            rustok_product::ProductCatalogCommandRuntime::in_process_with_pricing(
                db.clone(),
                event_bus.clone(),
                Some(product_pricing),
            )
            .with_brand_reference_port(Some(rustok_brand::in_process_brand_reference_port()))
            .expect("detached Product runtime retains its native owner")
            .with_shipping_profile_port(std::sync::Arc::new(crate::ShippingProfileService::new(
                db.clone(),
            )))
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "failed to configure shipping profile port in product catalog command runtime; using unconfigured runtime");
                rustok_product::ProductCatalogCommandRuntime::in_process(db.clone(), event_bus.clone())
            });
        #[cfg(feature = "marketplace-financial")]
        let marketplace_financial_runtime =
            crate::MarketplaceFinancialRuntime::in_process(db.clone(), event_bus.clone());

        let cart_shipping_runtime = shipping_option_read_runtime
            .cart_shipping_runtime()
            .with_region_tax_policy(crate::graphql_runtime::native_cart_region_tax_policy())
            .with_tax_calculation_port(rustok_tax::in_process_tax_calculation_port());
        let inventory = rustok_inventory::in_process_inventory_checkout_ports(
            crate::services::context::inventory_product_reference_from_catalog(
                &product_catalog_read_runtime,
            ),
            db.clone(),
            event_bus.clone(),
        );
        Self {
            checkout_order_lifecycle: Some(rustok_order::in_process_checkout_order_lifecycle_binding(db.clone(), event_bus.clone(), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))),
            cart_storefront_port: cart_shipping_runtime.storefront_port(db.clone()),
            cart_checkout_admission: Some(cart_shipping_runtime.storefront_checkout_admission_port(db.clone())),
            customer_read_port: Some(rustok_customer::in_process_customer_read_port(db.clone())),
            channel_locales: Some(rustok_test_utils::locale_policy::fixture_channel_locale_read_policy()),
            region_read_port: Some(rustok_region::in_process_region_read_port(db.clone())),
            inventory_availability_port: Some(inventory.availability_port()),
            checkout_inventory: Some(inventory),
            fulfillment_execution_port: Some(rustok_fulfillment::in_process_checkout_fulfillment_execution_port(db.clone())),
            return_restock_port: Some(rustok_inventory::return_restock::in_process_return_restock_port(
                inventory_reference.clone(), db.clone(), event_bus.clone(),
            )),
            checkout_order_projection: Some(rustok_order::in_process_checkout_order_projection_read_port(db.clone(), event_bus.clone(), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))),
            checkout_order_settlement: Some(rustok_order::in_process_checkout_order_payment_settlement_port(db.clone(), event_bus.clone(), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))),
            order_compensation_port: Some(rustok_order::in_process_checkout_order_compensation_with_effect(
                db.clone(),
                event_bus.clone(),
                crate::services::checkout_inventory_order_cancellation::checkout_inventory_compensation_effect(inventory_cancellation),
                Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))),
            payment_admission_fence: Some(rustok_payment::in_process_checkout_payment_admission_fence_port()),
            cart_transaction: Some(rustok_cart::in_process_cart_checkout_transaction_port()),
            payment_execution_port: Some(std::sync::Arc::new(rustok_payment::InProcessCheckoutPaymentExecutionPort::with_provider_registry(db.clone(), payment_provider_registry.clone(), checkout_execution_admission_port(db.clone())))),
            payment_compensation_port: Some(std::sync::Arc::new(
                rustok_payment::InProcessCheckoutPaymentCompensationPort::with_provider_registry(
                    db.clone(),
                    payment_provider_registry.clone(),
                ),
            )),
            pricing_read_port: Some(rustok_pricing::in_process_pricing_read_port(
                db.clone(),
                event_bus.clone(),
                product_catalog_read_runtime.clone(), crate::graphql_runtime::native_pricing_channel_runtime(db.clone()),
Some(rustok_region::in_process_region_read_port(db.clone())),
)),
            stored_channel_admission: Some(
                rustok_channel::ports::in_process_active_selection_port(db.clone()),
            ),
            db,
            event_bus,
            #[cfg(test)]
            fulfillment_provider_registry,
            shipping_option_read_runtime,
            shipping_option_admin_command_runtime,
            fulfillment_lifecycle_read_runtime,
            fulfillment_admin_command_runtime,
            fulfillment_admin_create_command_runtime,
            order_read_runtime,
            #[cfg(test)]
            shipment_projector,
            order_admin_command_runtime,
            order_post_order_command_runtime,
            payment_order_read_runtime,
            payment_cart_read_runtime,
            payment_collection_runtime,
            payment_admin_read_runtime,
            payment_admin_collection_command_runtime,
            payment_admin_refund_command_runtime,
            selected_product_catalog_read_port: Some(product_catalog_read_runtime.read_port()),
            selected_product_catalog_command_port: Some(product_catalog_command_runtime.command_port()),
            product_media_maintenance_port: product_catalog_command_runtime.media_maintenance_port(),
            product_detail_read_port: Some(product_catalog_read_runtime.storefront_detail_read_port()),
            product_http_read_port: product_catalog_read_runtime.storefront_http_read_port(),
            #[cfg(feature = "marketplace-financial")]
            marketplace_financial_runtime,
        }
    }

    /// Replaces the stock owner used by fulfillment ship / cancel / reopen commands.
    ///
    /// `in_process` wires the inventory-backed port; deployments that do not track stock and
    /// fixtures that do not seed reservations pass a [`rustok_fulfillment::NoopShipmentStockPort`].
    #[cfg(test)]
    #[must_use]
    pub fn with_shipment_stock_port(
        mut self,
        port: std::sync::Arc<
            dyn rustok_fulfillment_ports::ShipmentStockPort<sea_orm::DatabaseTransaction>,
        >,
    ) -> Self {
        self.fulfillment_admin_command_runtime =
            crate::projecting_fulfillment_admin_command_runtime(
                rustok_fulfillment_ports::FulfillmentAdminCommandRuntime::new(rustok_fulfillment::in_process_fulfillment_admin_command_port_with_shipment_stock(
                    self.db.clone(),
                    self.fulfillment_provider_registry.clone(),
                    port,
                )),
                self.shipment_projector.clone(),
            );
        self
    }

    fn selected_order_compensation_port(
        &self,
    ) -> Option<std::sync::Arc<dyn rustok_order_ports::CheckoutOrderCompensationPort>> {
        self.order_compensation_port.clone()
    }

    fn selected_payment_compensation_port(
        &self,
    ) -> Option<std::sync::Arc<dyn rustok_payment_ports::CheckoutPaymentCompensationPort>> {
        self.payment_compensation_port.clone()
    }

    fn checkout_inventory(
        &self,
    ) -> rustok_web::HttpResult<&rustok_inventory_ports::InventoryCheckoutPorts> {
        self.checkout_inventory.as_ref().ok_or_else(|| {
            rustok_web::HttpError::service_unavailable(
                "commerce_inventory_unavailable",
                "Checkout Inventory is temporarily unavailable",
            )
        })
    }

    fn db_clone(&self) -> DatabaseConnection {
        self.db.clone()
    }

    fn db(&self) -> &DatabaseConnection {
        &self.db
    }

    fn event_bus(&self) -> TransactionalEventBus {
        self.event_bus.clone()
    }

    fn cart_storefront_port(&self) -> std::sync::Arc<dyn CartStorefrontPort> {
        self.cart_storefront_port.clone()
    }

    fn shipping_option_read_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_fulfillment_ports::ShippingOptionReadPort> {
        self.shipping_option_read_runtime
            .shipping_option_read_port()
    }

    fn shipping_option_admin_read_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_fulfillment_ports::ShippingOptionAdminReadPort> {
        self.shipping_option_read_runtime
            .shipping_option_admin_read_port()
    }

    fn shipping_option_admin_command_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_fulfillment_ports::ShippingOptionAdminCommandPort> {
        self.shipping_option_admin_command_runtime.command_port()
    }

    fn fulfillment_read_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_fulfillment_ports::FulfillmentReadPort> {
        self.fulfillment_lifecycle_read_runtime
            .fulfillment_read_port()
    }

    fn fulfillment_admin_command_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_fulfillment_ports::FulfillmentAdminCommandPort> {
        self.fulfillment_admin_command_runtime.command_port()
    }

    fn fulfillment_admin_create_command_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_fulfillment_ports::FulfillmentAdminCreateCommandPort> {
        self.fulfillment_admin_create_command_runtime.command_port()
    }

    fn order_read_port(&self) -> std::sync::Arc<dyn rustok_order_ports::OrderReadPort> {
        self.order_read_runtime.order_read_port()
    }

    fn order_admin_command_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_order_ports::OrderAdminCommandPort> {
        self.order_admin_command_runtime.command_port()
    }

    fn order_post_order_command_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_order_ports::OrderPostOrderCommandPort> {
        self.order_post_order_command_runtime.command_port()
    }

    fn payment_order_read_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_payment_ports::PaymentOrderReadPort> {
        self.payment_order_read_runtime.read_port()
    }

    fn payment_cart_read_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_payment_ports::PaymentCartReadPort> {
        self.payment_cart_read_runtime.read_port()
    }

    fn payment_collection_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_payment_ports::PaymentCollectionPort> {
        self.payment_collection_runtime.port()
    }

    fn payment_admin_read_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_payment_ports::PaymentAdminReadPort> {
        self.payment_admin_read_runtime.read_port()
    }

    fn payment_admin_collection_command_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_payment_ports::PaymentAdminCollectionCommandPort> {
        self.payment_admin_collection_command_runtime.command_port()
    }

    fn payment_admin_refund_command_port(
        &self,
    ) -> std::sync::Arc<dyn rustok_payment_ports::PaymentAdminRefundCommandPort> {
        self.payment_admin_refund_command_runtime.command_port()
    }

    fn return_completion_orchestration(&self) -> crate::ReturnCompletionOrchestrationService {
        crate::ReturnCompletionOrchestrationService::new(
            self.db_clone(),
            self.order_read_port(),
            self.order_post_order_command_port(),
            self.payment_admin_read_port(),
            self.payment_admin_refund_command_port(),
            self.return_restock_port.clone(),
        )
    }

    fn product_catalog_read_port(
        &self,
    ) -> rustok_web::HttpResult<std::sync::Arc<dyn rustok_product_ports::ProductCatalogReadPort>>
    {
        self.selected_product_catalog_read_port
            .clone()
            .ok_or_else(|| {
                rustok_web::HttpError::service_unavailable(
                    "commerce_product_dependency_unavailable",
                    "Product dependency is temporarily unavailable",
                )
                .with_retryable(true)
            })
    }

    fn pricing_read_port(
        &self,
    ) -> rustok_web::HttpResult<std::sync::Arc<dyn rustok_pricing_ports::PricingReadPort>> {
        self.pricing_read_port.clone().ok_or_else(|| {
            rustok_web::port_error_to_http_error(rustok_api::PortError::unavailable(
                "commerce.storefront_pricing_provider_missing",
                "Storefront Pricing provider is unavailable",
            ))
        })
    }

    fn inventory_availability_port(
        &self,
    ) -> rustok_web::HttpResult<std::sync::Arc<dyn rustok_inventory_ports::InventoryReservationPort>>
    {
        self.inventory_availability_port.clone().ok_or_else(|| {
            rustok_web::HttpError::service_unavailable(
                "commerce_inventory_unavailable",
                "Inventory availability is temporarily unavailable",
            )
            .with_retryable(true)
        })
    }

    fn product_storefront_http_read_port(
        &self,
    ) -> Option<std::sync::Arc<dyn rustok_product_ports::ProductStorefrontHttpReadPort>> {
        self.product_http_read_port.clone()
    }

    fn product_detail_read_port(
        &self,
    ) -> rustok_web::HttpResult<
        std::sync::Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>,
    > {
        self.product_detail_read_port.clone().ok_or_else(|| {
            rustok_web::HttpError::service_unavailable(
                "commerce_product_dependency_unavailable",
                "Product dependency is temporarily unavailable",
            )
            .with_retryable(true)
        })
    }

    fn product_catalog_command_port(
        &self,
    ) -> rustok_web::HttpResult<std::sync::Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>
    {
        self.selected_product_catalog_command_port
            .clone()
            .ok_or_else(|| {
                rustok_web::HttpError::new(
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    "commerce_admin_product_storage_unavailable",
                    "Product storage is temporarily unavailable",
                )
                .with_retryable(true)
            })
    }

    #[cfg(feature = "marketplace-financial")]
    fn marketplace_financial_operator_service(&self) -> crate::MarketplaceFinancialOperatorService {
        self.marketplace_financial_runtime
            .operator_service(self.db_clone(), self.event_bus())
    }

    #[cfg(feature = "marketplace-financial")]
    fn marketplace_reversal_operator_service(&self) -> crate::MarketplaceReversalOperatorService {
        self.marketplace_financial_runtime
            .reversal_operator_service(self.db_clone())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CommerceControllerError {
    #[error("Commerce HTTP routes require {0} in HostRuntimeContext")]
    MissingHostDependency(&'static str),
}

impl CommerceHttpRuntime {
    fn from_host(runtime: &HostRuntimeContext) -> Result<Self, CommerceControllerError> {
        let inventory_cancellation =
            crate::graphql_runtime::selected_inventory_cancellation_from_host(runtime);
        let event_bus = runtime.shared_get::<TransactionalEventBus>().ok_or(
            CommerceControllerError::MissingHostDependency("TransactionalEventBus"),
        )?;

        let cart_storefront_port =
            crate::graphql_runtime::selected_cart_storefront_from_host(runtime).ok_or(
                CommerceControllerError::MissingHostDependency("CartStorefrontPort"),
            )?;
        #[cfg(test)]
        let fulfillment_provider_registry = runtime
            .shared_get::<FulfillmentProviderRegistry>()
            .unwrap_or_else(FulfillmentProviderRegistry::with_manual_provider);
        let shipping_option_read_runtime =
            crate::graphql_runtime::selected_shipping_option_read_from_host(runtime);
        let shipping_option_admin_command_runtime =
            crate::graphql_runtime::selected_shipping_option_admin_command_from_host(runtime);
        let fulfillment_lifecycle_read_runtime =
            crate::graphql_runtime::selected_fulfillment_lifecycle_read_from_host(runtime);
        let order_read_runtime =
            crate::graphql_runtime::selected_order_read_runtime_from_host(runtime).ok_or(
                CommerceControllerError::MissingHostDependency("CommerceOrderReadRuntime"),
            )?;
        let fulfillment_admin_command_runtime =
            crate::graphql_runtime::selected_fulfillment_admin_command_from_host(runtime);
        let owner_order_commands =
            crate::graphql_runtime::selected_order_admin_command_from_host(runtime);
        let shipment_projector = crate::OrderShipmentProjector::new(
            order_read_runtime.order_read_port(),
            owner_order_commands.command_port(),
            fulfillment_lifecycle_read_runtime.fulfillment_read_port(),
        );
        // Order shipment status follows fulfillment truth.
        let fulfillment_admin_command_runtime = crate::projecting_fulfillment_admin_command_runtime(
            fulfillment_admin_command_runtime,
            shipment_projector.clone(),
        );
        let fulfillment_admin_create_command_runtime =
            crate::graphql_runtime::selected_fulfillment_admin_create_command_from_host(runtime);
        // Admin cancellation must unwind fulfillments and payments, not only flip the status.

        let order_post_order_command_runtime =
            crate::graphql_runtime::selected_order_post_order_command_from_host(runtime);
        let payment_order_read_runtime =
            crate::graphql_runtime::selected_payment_order_read_from_host(runtime)
                .unwrap_or_else(rustok_payment_ports::PaymentOrderReadRuntime::unavailable);
        let payment_cart_read_runtime =
            crate::graphql_runtime::selected_payment_cart_read_from_host(runtime)
                .unwrap_or_else(rustok_payment_ports::PaymentCartReadRuntime::unavailable);
        let payment_collection_runtime =
            crate::graphql_runtime::selected_payment_collection_from_host(runtime)
                .unwrap_or_else(rustok_payment_ports::PaymentCollectionRuntime::unavailable);
        let payment_admin_read_runtime =
            crate::graphql_runtime::selected_payment_admin_read_from_host(runtime)
                .unwrap_or_else(rustok_payment_ports::PaymentAdminReadRuntime::unavailable);
        let payment_admin_collection_command_runtime =
            crate::graphql_runtime::selected_payment_admin_collection_command_from_host(runtime)
                .unwrap_or_else(
                    rustok_payment_ports::PaymentAdminCollectionCommandRuntime::unavailable,
                );
        let payment_admin_refund_command_runtime =
            crate::graphql_runtime::selected_payment_admin_refund_command_from_host(runtime)
                .unwrap_or_else(
                    rustok_payment_ports::PaymentAdminRefundCommandRuntime::unavailable,
                );
        let order_admin_command_runtime = crate::orchestrated_order_admin_command_runtime(
            owner_order_commands,
            crate::OrderCancellationOrchestrator::new(
                runtime.db_clone(),
                crate::graphql_runtime::selected_order_cancellation_from_host(runtime),
                fulfillment_lifecycle_read_runtime.fulfillment_read_port(),
                fulfillment_admin_command_runtime.command_port(),
                payment_admin_read_runtime.read_port(),
                payment_admin_collection_command_runtime.command_port(),
                payment_admin_refund_command_runtime.command_port(),
                inventory_cancellation.clone(),
            ),
            shipment_projector.clone(),
        );
        let selected_product_catalog_command_port = runtime.shared_get::<Option<std::sync::Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>>()
            .or_else(|| runtime.shared_get::<std::sync::Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>().map(Some))
            .ok_or(CommerceControllerError::MissingHostDependency("ProductCatalogCommandPort"))?;
        let product_media_maintenance_port = runtime.shared_get::<Option<std::sync::Arc<dyn rustok_product_ports::ProductMediaMaintenancePort>>>()
            .unwrap_or_else(|| runtime.shared_get::<std::sync::Arc<dyn rustok_product_ports::ProductMediaMaintenancePort>>());
        #[cfg(feature = "marketplace-financial")]
        let marketplace_financial_runtime = runtime
            .shared_get::<crate::MarketplaceFinancialRuntime>()
            .ok_or(CommerceControllerError::MissingHostDependency(
                "MarketplaceFinancialRuntime",
            ))?;
        Ok(Self {
            checkout_order_lifecycle:
                crate::graphql_runtime::selected_checkout_order_lifecycle_from_host(runtime),
            db: runtime.db_clone(),
            cart_storefront_port,
            customer_read_port: runtime
                .shared_get::<std::sync::Arc<dyn rustok_customer_ports::CustomerReadPort>>(),
            checkout_inventory: crate::graphql_runtime::selected_checkout_inventory_from_host(
                runtime,
            ),
            fulfillment_execution_port:
                crate::graphql_runtime::selected_checkout_fulfillment_from_host(runtime),
            return_restock_port: crate::graphql_runtime::selected_return_restock_from_host(runtime),
            inventory_availability_port:
                crate::graphql_runtime::selected_inventory_availability_from_host(runtime),
            checkout_order_projection:
                crate::graphql_runtime::selected_checkout_order_projection_from_host(runtime),
            checkout_order_settlement:
                crate::graphql_runtime::selected_checkout_order_settlement_from_host(runtime),
            order_compensation_port: crate::graphql_runtime::selected_order_compensation_from_host(
                runtime,
            ),
            payment_admission_fence:
                crate::graphql_runtime::selected_checkout_payment_admission_fence_from_host(runtime),
            cart_transaction: crate::graphql_runtime::selected_checkout_cart_transaction_from_host(
                runtime,
            ),
            cart_checkout_admission:
                crate::graphql_runtime::selected_checkout_cart_admission_from_host(runtime),
            payment_execution_port:
                crate::graphql_runtime::selected_checkout_payment_execution_from_host(runtime),
            payment_compensation_port:
                crate::graphql_runtime::selected_checkout_payment_compensation_from_host(runtime),
            channel_locales: crate::graphql_runtime::channel_locales_from_host(runtime),
            region_read_port: crate::graphql_runtime::selected_region_read_from_host(runtime),
            pricing_read_port: crate::graphql_runtime::selected_pricing_read_from_host(runtime),
            stored_channel_admission:
                crate::storefront_channel::selected_channel_admission_from_host(runtime),
            event_bus,
            #[cfg(test)]
            fulfillment_provider_registry,
            shipping_option_read_runtime,
            shipping_option_admin_command_runtime,
            fulfillment_lifecycle_read_runtime,
            fulfillment_admin_command_runtime,
            fulfillment_admin_create_command_runtime,
            order_read_runtime,
            #[cfg(test)]
            shipment_projector,
            order_admin_command_runtime,
            order_post_order_command_runtime,
            payment_order_read_runtime,
            payment_cart_read_runtime,
            payment_collection_runtime,
            payment_admin_read_runtime,
            payment_admin_collection_command_runtime,
            payment_admin_refund_command_runtime,
            selected_product_catalog_read_port:
                crate::graphql_runtime::selected_product_read_from_host(runtime),
            selected_product_catalog_command_port,
            product_media_maintenance_port,
            product_detail_read_port: crate::graphql_runtime::selected_product_detail_from_host(
                runtime,
            ),
            product_http_read_port: crate::graphql_runtime::selected_product_http_from_host(
                runtime,
            ),
            #[cfg(feature = "marketplace-financial")]
            marketplace_financial_runtime,
        })
    }
}

pub fn axum_router(runtime: &HostRuntimeContext) -> Result<axum::Router, CommerceControllerError> {
    let state = CommerceHttpRuntime::from_host(runtime)?;
    let router = axum::Router::new()
        .nest("/store", store::axum_router())
        .nest("/admin", admin::axum_router())
        .nest(
            "/admin/checkout-operations",
            checkout_operations::axum_router(),
        )
        .nest(
            "/admin/return-completion-operations",
            return_completion_operations::axum_router(),
        )
        .nest(
            "/admin/fulfillment-provider-operations",
            reconciliation::axum_router(),
        );
    #[cfg(feature = "marketplace-financial")]
    let router = router.nest(
        "/admin/marketplace-financial",
        marketplace_financial::axum_router().merge(marketplace_reversal_financial::axum_router()),
    );
    Ok(router.with_state(state))
}
