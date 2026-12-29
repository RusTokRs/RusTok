use std::sync::Arc;

use rustok_api::PortError;

use crate::{
    CheckoutPaymentCompensationPort, CheckoutPaymentExecutionPort,
    PaymentAdminCollectionCommandPort, PaymentAdminReadPort, PaymentAdminRefundCommandPort,
    PaymentCartReadPort, PaymentCollectionPort, PaymentOrderReadPort, PaymentProviderEventReadPort,
};

/// Explicit, process-level native bindings for Payment owner operations used by Commerce.
/// All bound adapters must address the same authority and durable state as the other owner ports.
#[derive(Clone, Default)]
pub struct PaymentCommerceBinding {
    collection: Option<Arc<dyn PaymentCollectionPort>>,
    checkout_execution: Option<Arc<dyn CheckoutPaymentExecutionPort>>,
    checkout_compensation: Option<Arc<dyn CheckoutPaymentCompensationPort>>,
    cart_read: Option<Arc<dyn PaymentCartReadPort>>,
    admin_read: Option<Arc<dyn PaymentAdminReadPort>>,
    provider_event_read: Option<Arc<dyn PaymentProviderEventReadPort>>,
    order_read: Option<Arc<dyn PaymentOrderReadPort>>,
    admin_collection_commands: Option<Arc<dyn PaymentAdminCollectionCommandPort>>,
    admin_refund_commands: Option<Arc<dyn PaymentAdminRefundCommandPort>>,
}

impl PaymentCommerceBinding {
    pub fn register_checkout_execution(
        &mut self,
        port: Arc<dyn CheckoutPaymentExecutionPort>,
    ) -> Result<(), PortError> {
        register(&mut self.checkout_execution, port, "checkout_execution")
    }
    pub fn checkout_execution(&self) -> Option<Arc<dyn CheckoutPaymentExecutionPort>> {
        self.checkout_execution.clone()
    }
    pub fn register_checkout_compensation(
        &mut self,
        port: Arc<dyn CheckoutPaymentCompensationPort>,
    ) -> Result<(), PortError> {
        register(
            &mut self.checkout_compensation,
            port,
            "checkout_compensation",
        )
    }
    pub fn checkout_compensation(&self) -> Option<Arc<dyn CheckoutPaymentCompensationPort>> {
        self.checkout_compensation.clone()
    }

    pub fn register_collection(
        &mut self,
        port: Arc<dyn PaymentCollectionPort>,
    ) -> Result<(), PortError> {
        register(&mut self.collection, port, "collection")
    }

    pub fn collection(&self) -> Option<Arc<dyn PaymentCollectionPort>> {
        self.collection.clone()
    }

    pub fn register_cart_read(
        &mut self,
        port: Arc<dyn PaymentCartReadPort>,
    ) -> Result<(), PortError> {
        register(&mut self.cart_read, port, "cart_read")
    }

    pub fn cart_read(&self) -> Option<Arc<dyn PaymentCartReadPort>> {
        self.cart_read.clone()
    }

    pub fn register_admin_read(
        &mut self,
        port: Arc<dyn PaymentAdminReadPort>,
    ) -> Result<(), PortError> {
        register(&mut self.admin_read, port, "admin_read")
    }

    pub fn admin_read(&self) -> Option<Arc<dyn PaymentAdminReadPort>> {
        self.admin_read.clone()
    }

    pub fn register_provider_event_read(
        &mut self,
        port: Arc<dyn PaymentProviderEventReadPort>,
    ) -> Result<(), PortError> {
        register(&mut self.provider_event_read, port, "provider_event_read")
    }

    pub fn provider_event_read(&self) -> Option<Arc<dyn PaymentProviderEventReadPort>> {
        self.provider_event_read.clone()
    }

    pub fn register_order_read(
        &mut self,
        port: Arc<dyn PaymentOrderReadPort>,
    ) -> Result<(), PortError> {
        register(&mut self.order_read, port, "order_read")
    }

    pub fn order_read(&self) -> Option<Arc<dyn PaymentOrderReadPort>> {
        self.order_read.clone()
    }

    pub fn register_admin_collection_commands(
        &mut self,
        port: Arc<dyn PaymentAdminCollectionCommandPort>,
    ) -> Result<(), PortError> {
        register(
            &mut self.admin_collection_commands,
            port,
            "admin_collection_commands",
        )
    }

    pub fn admin_collection_commands(&self) -> Option<Arc<dyn PaymentAdminCollectionCommandPort>> {
        self.admin_collection_commands.clone()
    }

    pub fn register_admin_refund_commands(
        &mut self,
        port: Arc<dyn PaymentAdminRefundCommandPort>,
    ) -> Result<(), PortError> {
        register(
            &mut self.admin_refund_commands,
            port,
            "admin_refund_commands",
        )
    }

    pub fn admin_refund_commands(&self) -> Option<Arc<dyn PaymentAdminRefundCommandPort>> {
        self.admin_refund_commands.clone()
    }
}

fn register<T: ?Sized>(
    slot: &mut Option<Arc<T>>,
    port: Arc<T>,
    name: &str,
) -> Result<(), PortError> {
    if slot.is_some() {
        return Err(PortError::conflict(
            "payment.commerce_port_already_registered",
            format!("The Payment {name} port already has a registration"),
        ));
    }
    *slot = Some(port);
    Ok(())
}
