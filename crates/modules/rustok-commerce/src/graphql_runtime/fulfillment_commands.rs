use std::sync::Arc;

use async_graphql::Context;
use rustok_api::{HostRuntimeContext, graphql::GraphqlRuntimeInputs};
use rustok_fulfillment_ports::{
    FulfillmentAdminCommandBinding, FulfillmentAdminCommandPort, FulfillmentAdminCommandRuntime,
    FulfillmentAdminCreateCommandBinding, FulfillmentAdminCreateCommandPort,
    FulfillmentAdminCreateCommandRuntime,
};

/// Host-selected Fulfillment owner commands consumed by mounted Commerce GraphQL mutations.
///
/// Commerce composes the existing lifecycle and manual-create command capabilities but does not
/// own Fulfillment persistence, provider journals, or provider execution. Hosts may inject either
/// owner capability independently; missing selection is typed unavailable.
/// Native construction stays at the host composition root.
#[derive(Clone)]
pub struct CommerceFulfillmentCommandRuntime {
    lifecycle_commands: FulfillmentAdminCommandRuntime,
    create_commands: FulfillmentAdminCreateCommandRuntime,
}

impl CommerceFulfillmentCommandRuntime {
    pub fn new(
        lifecycle_commands: FulfillmentAdminCommandRuntime,
        create_commands: FulfillmentAdminCreateCommandRuntime,
    ) -> Self {
        Self {
            lifecycle_commands,
            create_commands,
        }
    }

    pub(crate) fn from_graphql_inputs(inputs: &GraphqlRuntimeInputs) -> Self {
        Self::from_host(inputs.host())
    }

    pub(crate) fn from_host(host: &HostRuntimeContext) -> Self {
        Self::new(
            selected_fulfillment_admin_command_from_host(host),
            selected_fulfillment_admin_create_command_from_host(host),
        )
    }

    pub(crate) fn from_detached_context(ctx: &Context<'_>) -> Self {
        if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
            return Self::from_host(inputs.host());
        }
        type Lifecycle = Arc<dyn FulfillmentAdminCommandPort>;
        type Create = Arc<dyn FulfillmentAdminCreateCommandPort>;
        let legacy = ctx.data_opt::<Self>();
        let lifecycle = ctx
            .data_opt::<Option<Lifecycle>>()
            .cloned()
            .unwrap_or_else(|| {
                ctx.data_opt::<FulfillmentAdminCommandBinding>()
                    .and_then(|binding| binding.writer())
                    .or_else(|| ctx.data_opt::<Lifecycle>().cloned())
                    .or_else(|| {
                        ctx.data_opt::<FulfillmentAdminCommandRuntime>()
                            .map(|runtime| runtime.command_port())
                    })
                    .or_else(|| legacy.map(Self::lifecycle_command_port))
            });
        let create = ctx
            .data_opt::<Option<Create>>()
            .cloned()
            .unwrap_or_else(|| {
                ctx.data_opt::<FulfillmentAdminCreateCommandBinding>()
                    .and_then(|binding| binding.writer())
                    .or_else(|| ctx.data_opt::<Create>().cloned())
                    .or_else(|| {
                        ctx.data_opt::<FulfillmentAdminCreateCommandRuntime>()
                            .map(|runtime| runtime.command_port())
                    })
                    .or_else(|| legacy.map(Self::create_command_port))
            });
        Self::new(
            lifecycle
                .map(FulfillmentAdminCommandRuntime::new)
                .unwrap_or_else(FulfillmentAdminCommandRuntime::unavailable),
            create
                .map(FulfillmentAdminCreateCommandRuntime::new)
                .unwrap_or_else(FulfillmentAdminCreateCommandRuntime::unavailable),
        )
    }

    /// Wraps the lifecycle commands so shipped/delivered fulfillments advance the order status.
    pub fn with_shipment_projection(self, projector: crate::OrderShipmentProjector) -> Self {
        Self {
            lifecycle_commands: crate::projecting_fulfillment_admin_command_runtime(
                self.lifecycle_commands,
                projector,
            ),
            create_commands: self.create_commands,
        }
    }

    pub fn lifecycle_command_port(&self) -> Arc<dyn FulfillmentAdminCommandPort> {
        self.lifecycle_commands.command_port()
    }

    pub fn create_command_port(&self) -> Arc<dyn FulfillmentAdminCreateCommandPort> {
        self.create_commands.command_port()
    }
}

pub(crate) fn selected_fulfillment_admin_command_from_host(
    host: &HostRuntimeContext,
) -> FulfillmentAdminCommandRuntime {
    type Lifecycle = Arc<dyn FulfillmentAdminCommandPort>;
    host.shared_get::<Option<Lifecycle>>()
        .unwrap_or_else(|| {
            host.shared_get::<FulfillmentAdminCommandBinding>()
                .and_then(|binding| binding.writer())
                .or_else(|| host.shared_get::<Lifecycle>())
                .or_else(|| {
                    host.shared_get::<FulfillmentAdminCommandRuntime>()
                        .map(|runtime| runtime.command_port())
                })
                .or_else(|| {
                    host.shared_get::<CommerceFulfillmentCommandRuntime>()
                        .map(|runtime| runtime.lifecycle_command_port())
                })
        })
        .map(FulfillmentAdminCommandRuntime::new)
        .unwrap_or_else(FulfillmentAdminCommandRuntime::unavailable)
}

pub(crate) fn selected_fulfillment_admin_create_command_from_host(
    host: &HostRuntimeContext,
) -> FulfillmentAdminCreateCommandRuntime {
    type Create = Arc<dyn FulfillmentAdminCreateCommandPort>;
    host.shared_get::<Option<Create>>()
        .unwrap_or_else(|| {
            host.shared_get::<FulfillmentAdminCreateCommandBinding>()
                .and_then(|binding| binding.writer())
                .or_else(|| host.shared_get::<Create>())
                .or_else(|| {
                    host.shared_get::<FulfillmentAdminCreateCommandRuntime>()
                        .map(|runtime| runtime.command_port())
                })
                .or_else(|| {
                    host.shared_get::<CommerceFulfillmentCommandRuntime>()
                        .map(|runtime| runtime.create_command_port())
                })
        })
        .map(FulfillmentAdminCreateCommandRuntime::new)
        .unwrap_or_else(FulfillmentAdminCreateCommandRuntime::unavailable)
}
