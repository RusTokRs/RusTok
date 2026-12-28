use std::sync::Arc;

use rustok_api::PortError;

use crate::{
    CheckoutOrderIdentityPort, CheckoutOrderLifecyclePort, CheckoutOrderPaymentSettlementPort,
    CheckoutOrderProjectionReadPort, OrderAdminCommandPort, OrderPostOrderCommandPort,
    OrderReadPort, PaidOrderAdmissionReadPort,
};

/// Identity and staged writes must select the same durable Order authority.
#[derive(Clone)]
pub struct CheckoutOrderLifecycleBinding {
    identity: Arc<dyn CheckoutOrderIdentityPort>,
    commands: Arc<dyn CheckoutOrderLifecyclePort>,
}

impl CheckoutOrderLifecycleBinding {
    pub fn new(
        identity: Arc<dyn CheckoutOrderIdentityPort>,
        commands: Arc<dyn CheckoutOrderLifecyclePort>,
    ) -> Self {
        Self { identity, commands }
    }

    pub fn identity(&self) -> Arc<dyn CheckoutOrderIdentityPort> {
        self.identity.clone()
    }
    pub fn commands(&self) -> Arc<dyn CheckoutOrderLifecyclePort> {
        self.commands.clone()
    }
}

/// Explicit, process-level native bindings for Order owner operations used by Commerce.
/// All bound adapters must address the same authority and durable state as the other owner ports.
#[derive(Clone, Default)]
pub struct OrderCommerceBinding {
    read: Option<Arc<dyn OrderReadPort>>,
    admin_commands: Option<Arc<dyn OrderAdminCommandPort>>,
    post_order_commands: Option<Arc<dyn OrderPostOrderCommandPort>>,
    checkout_payment_settlement: Option<Arc<dyn CheckoutOrderPaymentSettlementPort>>,
    checkout_order_projection: Option<Arc<dyn CheckoutOrderProjectionReadPort>>,
    checkout_order_lifecycle: Option<CheckoutOrderLifecycleBinding>,
    paid_order_admission: Option<Arc<dyn PaidOrderAdmissionReadPort>>,
}

impl OrderCommerceBinding {
    pub fn register_read(&mut self, port: Arc<dyn OrderReadPort>) -> Result<(), PortError> {
        register(&mut self.read, port, "read")
    }

    pub fn read(&self) -> Option<Arc<dyn OrderReadPort>> {
        self.read.clone()
    }

    pub fn register_admin_commands(
        &mut self,
        port: Arc<dyn OrderAdminCommandPort>,
    ) -> Result<(), PortError> {
        register(&mut self.admin_commands, port, "admin_commands")
    }

    pub fn admin_commands(&self) -> Option<Arc<dyn OrderAdminCommandPort>> {
        self.admin_commands.clone()
    }

    pub fn register_post_order_commands(
        &mut self,
        port: Arc<dyn OrderPostOrderCommandPort>,
    ) -> Result<(), PortError> {
        register(&mut self.post_order_commands, port, "post_order_commands")
    }

    pub fn post_order_commands(&self) -> Option<Arc<dyn OrderPostOrderCommandPort>> {
        self.post_order_commands.clone()
    }
    pub fn register_checkout_payment_settlement(
        &mut self,
        port: Arc<dyn CheckoutOrderPaymentSettlementPort>,
    ) -> Result<(), PortError> {
        register(
            &mut self.checkout_payment_settlement,
            port,
            "checkout_payment_settlement",
        )
    }

    pub fn checkout_payment_settlement(
        &self,
    ) -> Option<Arc<dyn CheckoutOrderPaymentSettlementPort>> {
        self.checkout_payment_settlement.clone()
    }
    pub fn register_checkout_order_projection(
        &mut self,
        port: Arc<dyn CheckoutOrderProjectionReadPort>,
    ) -> Result<(), PortError> {
        register(
            &mut self.checkout_order_projection,
            port,
            "checkout_order_projection",
        )
    }

    pub fn checkout_order_projection(&self) -> Option<Arc<dyn CheckoutOrderProjectionReadPort>> {
        self.checkout_order_projection.clone()
    }
    pub fn register_checkout_order_lifecycle(
        &mut self,
        binding: CheckoutOrderLifecycleBinding,
    ) -> Result<(), PortError> {
        register(
            &mut self.checkout_order_lifecycle,
            binding,
            "checkout_order_lifecycle",
        )
    }

    pub fn checkout_order_lifecycle(&self) -> Option<CheckoutOrderLifecycleBinding> {
        self.checkout_order_lifecycle.clone()
    }
    pub fn register_paid_order_admission(
        &mut self,
        port: Arc<dyn PaidOrderAdmissionReadPort>,
    ) -> Result<(), PortError> {
        register(&mut self.paid_order_admission, port, "paid_order_admission")
    }
    pub fn paid_order_admission(&self) -> Option<Arc<dyn PaidOrderAdmissionReadPort>> {
        self.paid_order_admission.clone()
    }
}

fn register<T>(slot: &mut Option<T>, port: T, name: &str) -> Result<(), PortError> {
    if slot.is_some() {
        return Err(PortError::conflict(
            "order.commerce_port_already_registered",
            format!("The Order {name} port already has a registration"),
        ));
    }
    *slot = Some(port);
    Ok(())
}
