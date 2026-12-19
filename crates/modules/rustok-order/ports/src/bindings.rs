use std::sync::Arc;

use rustok_api::PortError;

use crate::{OrderAdminCommandPort, OrderPostOrderCommandPort, OrderReadPort};

/// Explicit, process-level native bindings for Order owner operations used by Commerce.
/// All bound adapters must address the same authority and durable state as the other owner ports.
#[derive(Clone, Default)]
pub struct OrderCommerceBinding {
    read: Option<Arc<dyn OrderReadPort>>,
    admin_commands: Option<Arc<dyn OrderAdminCommandPort>>,
    post_order_commands: Option<Arc<dyn OrderPostOrderCommandPort>>,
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
}

fn register<T: ?Sized>(
    slot: &mut Option<Arc<T>>,
    port: Arc<T>,
    name: &str,
) -> Result<(), PortError> {
    if slot.is_some() {
        return Err(PortError::conflict(
            "order.commerce_port_already_registered",
            format!("The Order {name} port already has a registration"),
        ));
    }
    *slot = Some(port);
    Ok(())
}
