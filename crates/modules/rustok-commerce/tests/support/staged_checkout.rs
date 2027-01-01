//! Explicit native fixture composition of the canonical staged checkout.
use rustok_commerce::dto::{CompleteCheckoutInput, CompleteCheckoutResponse};
/// No checkout domain logic lives in the fixture.
use rustok_commerce::{
    CheckoutCompensationService, CheckoutError, CheckoutPlanBuilder, CheckoutStagePipeline,
    RecoveringStagedCheckoutError, RecoveringStagedCheckoutService, StagedCheckoutError,
    StagedCheckoutService,
};
use rustok_core::events::TransactionalEventBus;
use rustok_inventory_ports::InventoryCheckoutPorts;
use rustok_product_ports::ProductCatalogReadPort;
use sea_orm::DatabaseConnection;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

pub struct StagedCheckoutFixture {
    db: DatabaseConnection,
    events: TransactionalEventBus,
    product: Arc<dyn ProductCatalogReadPort>,
    inventory: InventoryCheckoutPorts,
    channel: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    payment_execution: Arc<dyn rustok_payment_ports::CheckoutPaymentExecutionPort>,
    substitute_atomic_scope: bool,
}
impl StagedCheckoutFixture {
    pub fn new(
        db: DatabaseConnection,
        events: TransactionalEventBus,
        product: Arc<dyn ProductCatalogReadPort>,
        inventory: InventoryCheckoutPorts,
    ) -> Self {
        let channel = Some(rustok_channel::ports::in_process_active_selection_port(
            db.clone(),
        ));
        let payment_execution = rustok_payment::in_process_checkout_payment_execution_port(
            db.clone(),
            rustok_commerce::checkout_execution_admission_port(db.clone()),
        );
        Self {
            db,
            events,
            product,
            inventory,
            channel,
            payment_execution,
            substitute_atomic_scope: false,
        }
    }

    pub fn with_stored_channel_admission(
        mut self,
        channel: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    ) -> Self {
        self.channel = channel;
        self
    }

    pub fn with_payment_execution_port(
        mut self,
        port: Arc<dyn rustok_payment_ports::CheckoutPaymentExecutionPort>,
    ) -> Self {
        self.payment_execution = port;
        self
    }

    #[allow(
        dead_code,
        reason = "used by the checkout recovery fixture, not every shared fixture consumer"
    )]
    pub fn with_substituted_atomic_scope(mut self) -> Self {
        self.substitute_atomic_scope = true;
        self
    }

    pub async fn complete_checkout(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CompleteCheckoutInput,
    ) -> Result<CompleteCheckoutResponse, RecoveringStagedCheckoutError> {
        // A deliberate, stable test caller key: exact retries of the same request reuse it;
        // corrected inputs are new commands. Real transports supply their own key.
        let key = format!(
            "fixture-checkout:{}",
            hex::encode(Sha256::digest(serde_json::to_vec(&input).unwrap()))
        );
        let shipping = super::support::native_cart_shipping_runtime(self.db.clone());
        let binding = shipping.bind_atomic_checkout(
            self.db.clone(),
            rustok_cart::PrepareCartCheckoutSnapshotRequest {
                cart_id: input.cart_id,
                input: rustok_cart::UpdateCartContextInput {
                    email: None,
                    region_id: input.region_id,
                    country_code: input.country_code.clone(),
                    locale_code: input.locale.clone(),
                    selected_shipping_option_id: input.shipping_option_id,
                    shipping_selections: input.shipping_selections.clone(),
                },
            },
        );
        let plan = CheckoutPlanBuilder::new(
            self.db.clone(),
            rustok_test_host::storefront_languages(self.db.clone()),
            rustok_region::in_process_region_read_port(self.db.clone()),
            self.inventory.availability_port(),
            self.product.clone(),
            rustok_cart::in_process_marketplace_cart_snapshot_read_port(self.db.clone()),
            shipping.reader(),
        )
        .with_stored_channel_admission(self.channel.clone());
        let pipeline = CheckoutStagePipeline::new(
            self.db.clone(),
            self.events.clone(),
            self.inventory.reservation_port(),
            binding.port,
            rustok_fulfillment::in_process_checkout_fulfillment_execution_port(self.db.clone()),
            rustok_order::in_process_checkout_order_payment_settlement_port(
                self.db.clone(),
                self.events.clone(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_tenant_locale_policy()),
                )),
            ),
            rustok_order::in_process_checkout_order_projection_read_port(
                self.db.clone(),
                self.events.clone(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_tenant_locale_policy()),
                )),
            ),
            rustok_order::in_process_checkout_order_lifecycle_binding(
                self.db.clone(),
                self.events.clone(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_tenant_locale_policy()),
                )),
            ),
            self.payment_execution.clone(),
            Some(rustok_payment::in_process_checkout_payment_admission_fence_port()),
            Some(rustok_cart::in_process_cart_checkout_transaction_port()),
        )
        .with_stored_channel_admission(self.channel.clone());
        let handle: Arc<dyn rustok_cart_ports::AtomicCartCheckoutHandle> =
            if self.substitute_atomic_scope {
                Arc::new(SubstitutedAtomicScope {
                    inner: binding.handle,
                })
            } else {
                binding.handle
            };
        let staged = StagedCheckoutService::new(
            plan,
            pipeline,
            handle,
            self.db.clone(),
            self.events.clone(),
        )
        .with_cart_identity_read_port(
            rustok_cart::in_process_cart_checkout_identity_read_port(self.db.clone()),
        );
        let compensation = CheckoutCompensationService::new(
            self.db.clone(),
            self.events.clone(),
            self.inventory.reservation_port(),
            Some(rustok_order::in_process_checkout_order_compensation_port(
                self.db.clone(),
                self.events.clone(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_tenant_locale_policy()),
                )),
            )),
            Some(rustok_payment::in_process_checkout_payment_compensation_port(self.db.clone())),
            Some(rustok_payment::in_process_checkout_payment_admission_fence_port()),
            Some(rustok_cart::in_process_cart_checkout_transaction_port()),
        );
        RecoveringStagedCheckoutService::new(staged, compensation)
            .complete_checkout(tenant_id, actor_id, key, input)
            .await
    }
}

/// Unwrap only the genuine planner failure; don't manufacture legacy failure codes.
pub fn checkout_error(error: RecoveringStagedCheckoutError) -> CheckoutError {
    match error {
        RecoveringStagedCheckoutError::Staged(StagedCheckoutError::Checkout(error)) => error,
        other => panic!("expected typed checkout planner failure, got {other:?}"),
    }
}

struct SubstitutedAtomicScope {
    inner: Arc<dyn rustok_cart_ports::AtomicCartCheckoutHandle>,
}

#[async_trait::async_trait]
impl rustok_cart_ports::AtomicCartCheckoutHandle for SubstitutedAtomicScope {
    fn cart_id(&self) -> Uuid {
        self.inner.cart_id()
    }
    async fn prepare(
        &self,
        tenant_id: Uuid,
        allow_existing_lock: bool,
    ) -> Result<rustok_cart_ports::PreparedCartCheckoutSnapshot, rustok_api::PortError> {
        let mut snapshot = self.inner.prepare(tenant_id, allow_existing_lock).await?;
        snapshot.cart.id = Uuid::new_v4();
        Ok(snapshot)
    }
    async fn read_snapshot(
        &self,
        tenant_id: Uuid,
    ) -> Result<rustok_cart_ports::PreparedCartCheckoutSnapshot, rustok_api::PortError> {
        self.inner.read_snapshot(tenant_id).await
    }
}
