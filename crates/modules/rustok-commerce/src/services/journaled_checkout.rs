use rustok_cart::AtomicCartCheckoutHandle;
use rustok_core::events::TransactionalEventBus;
use rustok_payment::providers::PaymentProviderRegistry;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

use crate::dto::{CompleteCheckoutInput, CompleteCheckoutResponse};

use super::{
    CheckoutOperationError, CheckoutPlanBuilder, CheckoutService, CheckoutStagePipeline,
    DEFAULT_CHECKOUT_LEASE_SECONDS, RecoveringStagedCheckoutError, RecoveringStagedCheckoutService,
    StagedCheckoutService,
};

#[derive(Debug, Error)]
pub enum JournaledCheckoutError {
    #[error(transparent)]
    Operation(#[from] CheckoutOperationError),
    #[error(transparent)]
    Recovering(#[from] RecoveringStagedCheckoutError),
}

pub type JournaledCheckoutResult<T> = Result<T, JournaledCheckoutError>;

/// Explicit embedded composition of the staged checkout and compensation pipeline.
/// Callers supply the distinct Inventory identity and Order/Payment compensation capabilities.
pub struct JournaledCheckoutService {
    order_native_runtime: Option<rustok_order::OrderServiceRuntime>,
    fulfillment_execution_port: Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>,
    db: sea_orm::DatabaseConnection,
    events: TransactionalEventBus,
    storefront_languages: Option<rustok_api::StorefrontLanguages>,
    region_read_port: Option<Arc<dyn rustok_region_ports::RegionReadPort>>,
    product_catalog_read_port: Arc<dyn rustok_product_ports::ProductCatalogReadPort>,
    inventory_reservation_port: Arc<dyn rustok_inventory_ports::InventoryReservationPort>,
    inventory_reservation_identity_port:
        Arc<dyn rustok_inventory_ports::InventoryReservationIdentityPort>,
    stored_channel_admission: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    atomic_cart_checkout: Option<AtomicCartCheckoutHandle>,
    order_compensation_port: Option<Arc<dyn rustok_order::CheckoutOrderCompensationPort>>,
    payment_compensation_port: Option<Arc<dyn rustok_payment::CheckoutPaymentCompensationPort>>,
    payment_provider_registry: PaymentProviderRegistry,
    lease_seconds: i64,
}

impl JournaledCheckoutService {
    pub fn new(
        legacy_checkout: CheckoutService,
        db: sea_orm::DatabaseConnection,
        events: TransactionalEventBus,
        inventory_reservation_identity_port: Arc<
            dyn rustok_inventory_ports::InventoryReservationIdentityPort,
        >,
        order_compensation_port: Option<Arc<dyn rustok_order::CheckoutOrderCompensationPort>>,
        payment_compensation_port: Option<Arc<dyn rustok_payment::CheckoutPaymentCompensationPort>>,
        fulfillment_execution_port: Arc<
            dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort,
        >,
    ) -> Self {
        Self {
            order_native_runtime: None,
            fulfillment_execution_port,
            db,
            events,
            storefront_languages: legacy_checkout.selected_storefront_languages(),
            region_read_port: legacy_checkout.selected_region_read_port(),
            product_catalog_read_port: legacy_checkout.selected_product_catalog_read_port(),
            inventory_reservation_port: legacy_checkout.selected_inventory_reservation_port(),
            inventory_reservation_identity_port,
            stored_channel_admission: legacy_checkout.selected_stored_channel_admission(),
            atomic_cart_checkout: None,
            order_compensation_port,
            payment_compensation_port,
            payment_provider_registry: PaymentProviderRegistry::with_manual_provider(),
            lease_seconds: DEFAULT_CHECKOUT_LEASE_SECONDS,
        }
    }

    pub fn with_order_native_runtime(
        mut self,
        runtime: Option<rustok_order::OrderServiceRuntime>,
    ) -> Self {
        self.order_native_runtime = runtime;
        self
    }

    pub fn with_lease_seconds(mut self, lease_seconds: i64) -> Self {
        self.lease_seconds = lease_seconds;
        self
    }

    pub fn with_atomic_cart_checkout_handle(
        mut self,
        atomic_cart_checkout: AtomicCartCheckoutHandle,
    ) -> Self {
        self.atomic_cart_checkout = Some(atomic_cart_checkout);
        self
    }

    pub fn with_payment_provider_registry(
        mut self,
        payment_provider_registry: PaymentProviderRegistry,
    ) -> Self {
        self.payment_provider_registry = payment_provider_registry;
        self
    }

    pub async fn complete_checkout(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        idempotency_key: impl Into<String>,
        input: CompleteCheckoutInput,
    ) -> JournaledCheckoutResult<CompleteCheckoutResponse> {
        let atomic_cart_checkout = self.atomic_cart_checkout.clone().ok_or_else(|| {
            CheckoutOperationError::Validation(
                "journaled checkout requires an atomic cart checkout handle".to_string(),
            )
        })?;
        if atomic_cart_checkout.cart_id() != input.cart_id {
            return Err(CheckoutOperationError::Validation(format!(
                "atomic cart checkout is bound to cart {}, not {}",
                atomic_cart_checkout.cart_id(),
                input.cart_id
            ))
            .into());
        }

        let event_bus = self.events.clone();
        let reservation_port = self.inventory_reservation_identity_port.clone();
        let shipping = atomic_cart_checkout.shipping_runtime();
        let cart_port = shipping.checkout_port(self.db.clone());
        let plan_builder = CheckoutPlanBuilder::with_selected_region(
            self.db.clone(),
            self.storefront_languages.clone(),
            self.region_read_port.clone(),
            self.inventory_reservation_port.clone(),
            self.product_catalog_read_port.clone(),
        );
        let plan_builder = plan_builder
            .with_shipping_option_read_port(shipping.reader())
            .with_stored_channel_admission(self.stored_channel_admission.clone());
        let pipeline = CheckoutStagePipeline::new(
            self.db.clone(),
            event_bus.clone(),
            reservation_port.clone(),
            cart_port.clone(),
            self.fulfillment_execution_port.clone(),
        )
        .with_order_native_runtime(
            self.db.clone(),
            event_bus.clone(),
            self.order_native_runtime.clone(),
        )
        .with_stored_channel_admission(self.stored_channel_admission.clone())
        .with_payment_provider_registry(self.payment_provider_registry.clone());
        let staged = StagedCheckoutService::new(
            plan_builder,
            pipeline,
            atomic_cart_checkout,
            self.db.clone(),
            event_bus.clone(),
        )
        .with_lease_seconds(self.lease_seconds);
        let compensation = super::CheckoutCompensationService::new(
            self.db.clone(),
            event_bus,
            reservation_port,
            self.order_compensation_port.clone(),
            self.payment_compensation_port.clone(),
        )
        .with_lease_seconds(self.lease_seconds);

        RecoveringStagedCheckoutService::new(staged, compensation)
            .complete_checkout(tenant_id, actor_id, idempotency_key, input)
            .await
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn journaled_checkout_retains_the_legacy_selected_region_owner() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let foreign_db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let region = rustok_region::in_process_region_read_port(foreign_db.clone());
        let channel = rustok_channel::ports::in_process_active_selection_port(foreign_db);
        let events = rustok_test_utils::mock_non_durable_event_bus();
        let product =
            rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events.clone());
        let inventory = rustok_inventory::in_process_inventory_checkout_ports(
            crate::services::context::inventory_product_reference_from_catalog(&product),
            db.clone(),
            events.clone(),
        );
        let language_binding = rustok_test_host::storefront_languages(db.clone());
        let product_read = product.read_port();
        let reservation = inventory.availability_port();
        let checkout = CheckoutService::new(
            db.clone(),
            events.clone(),
            language_binding.clone(),
            region.clone(),
            rustok_cart::CartShippingRuntime::default().checkout_port(db.clone()),
            reservation.clone(),
            product_read.clone(),
        )
        .with_stored_channel_admission(Some(channel.clone()));
        let identity = inventory.reservation_port();
        let journaled = JournaledCheckoutService::new(
            checkout,
            db.clone(),
            events,
            identity.clone(),
            None,
            None,
            rustok_fulfillment::in_process_checkout_fulfillment_execution_port(db),
        );
        assert!(Arc::ptr_eq(
            &journaled.inventory_reservation_identity_port,
            &identity
        ));
        assert!(Arc::ptr_eq(
            &journaled.inventory_reservation_port,
            &reservation
        ));
        assert!(Arc::ptr_eq(
            &journaled.product_catalog_read_port,
            &product_read
        ));
        let retained = journaled.storefront_languages.as_ref().unwrap();
        assert!(Arc::ptr_eq(&retained.0, &language_binding.0));
        assert!(Arc::ptr_eq(
            journaled.region_read_port.as_ref().unwrap(),
            &region
        ));
        assert!(Arc::ptr_eq(
            journaled.stored_channel_admission.as_ref().unwrap(),
            &channel
        ));
    }
}
