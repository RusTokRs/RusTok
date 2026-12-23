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
/// Callers supply their Order and Payment compensation capabilities.
pub struct JournaledCheckoutService {
    db: sea_orm::DatabaseConnection,
    events: TransactionalEventBus,
    atomic_cart_checkout: Option<AtomicCartCheckoutHandle>,
    order_compensation_port: Option<Arc<dyn rustok_order::CheckoutOrderCompensationPort>>,
    payment_compensation_port: Option<Arc<dyn rustok_payment::CheckoutPaymentCompensationPort>>,
    payment_provider_registry: PaymentProviderRegistry,
    lease_seconds: i64,
}

impl JournaledCheckoutService {
    pub fn new(
        _legacy_checkout: CheckoutService,
        db: sea_orm::DatabaseConnection,
        events: TransactionalEventBus,
        order_compensation_port: Option<Arc<dyn rustok_order::CheckoutOrderCompensationPort>>,
        payment_compensation_port: Option<Arc<dyn rustok_payment::CheckoutPaymentCompensationPort>>,
    ) -> Self {
        Self {
            db,
            events,
            atomic_cart_checkout: None,
            order_compensation_port,
            payment_compensation_port,
            payment_provider_registry: PaymentProviderRegistry::with_manual_provider(),
            lease_seconds: DEFAULT_CHECKOUT_LEASE_SECONDS,
        }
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
        let inventory = rustok_inventory::InventoryCheckoutRuntime::in_process(
            crate::services::context::embedded_inventory_product_reference(&self.db.clone()),
            self.db.clone(),
            event_bus.clone(),
        );
        let reservation_port = inventory.reservation_port();
        let shipping = atomic_cart_checkout.shipping_runtime();
        let cart_port = shipping.checkout_port(self.db.clone());
        let plan_builder = CheckoutPlanBuilder::new(
            self.db.clone(),
            Arc::new(rustok_region::RegionService::new(self.db.clone())),
            inventory.availability_port(),
            Arc::new(rustok_product::CatalogService::new(
                self.db.clone(),
                event_bus.clone(),
            )),
        );
        let plan_builder = plan_builder.with_shipping_option_read_port(shipping.reader());
        let pipeline = CheckoutStagePipeline::new(
            self.db.clone(),
            event_bus.clone(),
            reservation_port.clone(),
            cart_port.clone(),
        )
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
