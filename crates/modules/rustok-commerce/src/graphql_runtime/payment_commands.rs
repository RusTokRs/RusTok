use std::sync::Arc;

use async_graphql::Context;
use rustok_api::{HostRuntimeContext, graphql::GraphqlRuntimeInputs};
use rustok_payment_ports::{
    PaymentAdminCollectionCommandPort, PaymentAdminCollectionCommandRuntime,
    PaymentAdminRefundCommandPort, PaymentAdminRefundCommandRuntime, PaymentCollectionPort,
    PaymentCollectionRuntime, PaymentCommerceBinding,
};

/// Host-selected Payment owner commands consumed by mounted Commerce GraphQL mutations.
///
/// Commerce composes the existing collection create/reuse, collection lifecycle, and refund
/// capabilities but does not own Payment persistence, provider journals, or provider execution.
/// Only the host supplies the owner runtimes.
#[derive(Clone)]
pub struct CommercePaymentCommandRuntime {
    collection_create_or_reuse: PaymentCollectionRuntime,
    collection_commands: PaymentAdminCollectionCommandRuntime,
    refund_commands: PaymentAdminRefundCommandRuntime,
}

impl CommercePaymentCommandRuntime {
    pub fn new(
        collection_create_or_reuse: PaymentCollectionRuntime,
        collection_commands: PaymentAdminCollectionCommandRuntime,
        refund_commands: PaymentAdminRefundCommandRuntime,
    ) -> Self {
        Self {
            collection_create_or_reuse,
            collection_commands,
            refund_commands,
        }
    }

    pub fn unavailable() -> Self {
        Self::new(
            PaymentCollectionRuntime::unavailable(),
            PaymentAdminCollectionCommandRuntime::unavailable(),
            PaymentAdminRefundCommandRuntime::unavailable(),
        )
    }

    pub fn collection_create_or_reuse_port(&self) -> Arc<dyn PaymentCollectionPort> {
        self.collection_create_or_reuse.port()
    }

    pub fn collection_command_port(&self) -> Arc<dyn PaymentAdminCollectionCommandPort> {
        self.collection_commands.command_port()
    }

    pub fn refund_command_port(&self) -> Arc<dyn PaymentAdminRefundCommandPort> {
        self.refund_commands.command_port()
    }

    pub fn selected_collection_create_or_reuse_port(
        &self,
    ) -> Option<Arc<dyn PaymentCollectionPort>> {
        self.collection_create_or_reuse.selected_port()
    }

    pub fn selected_collection_command_port(
        &self,
    ) -> Option<Arc<dyn PaymentAdminCollectionCommandPort>> {
        self.collection_commands.selected_command_port()
    }

    pub fn selected_refund_command_port(&self) -> Option<Arc<dyn PaymentAdminRefundCommandPort>> {
        self.refund_commands.selected_command_port()
    }
}

type PaymentCollection = Arc<dyn PaymentCollectionPort>;

pub(crate) fn selected_payment_collection_from_host(
    host: &HostRuntimeContext,
) -> Option<PaymentCollectionRuntime> {
    if let Some(selected) = host.shared_get::<Option<PaymentCollection>>() {
        return Some(
            selected
                .map(PaymentCollectionRuntime::new)
                .unwrap_or_else(PaymentCollectionRuntime::unavailable),
        );
    }
    host.shared_get::<PaymentCommerceBinding>()
        .and_then(|binding| binding.collection())
        .or_else(|| host.shared_get::<PaymentCollection>())
        .map(PaymentCollectionRuntime::new)
        .or_else(|| host.shared_get::<PaymentCollectionRuntime>())
        .or_else(|| {
            host.shared_get::<CommercePaymentCommandRuntime>()
                .map(|runtime| runtime.collection_create_or_reuse)
        })
}

fn detached_payment_collection(ctx: &Context<'_>) -> PaymentCollectionRuntime {
    if let Some(selected) = ctx.data_opt::<Option<PaymentCollection>>() {
        return selected
            .clone()
            .map(PaymentCollectionRuntime::new)
            .unwrap_or_else(PaymentCollectionRuntime::unavailable);
    }
    ctx.data_opt::<PaymentCommerceBinding>()
        .and_then(|binding| binding.collection())
        .or_else(|| ctx.data_opt::<PaymentCollection>().cloned())
        .map(PaymentCollectionRuntime::new)
        .or_else(|| ctx.data_opt::<PaymentCollectionRuntime>().cloned())
        .or_else(|| {
            ctx.data_opt::<CommercePaymentCommandRuntime>()
                .map(|runtime| runtime.collection_create_or_reuse.clone())
        })
        .unwrap_or_else(PaymentCollectionRuntime::unavailable)
}

type PaymentAdminCollectionCommand = Arc<dyn PaymentAdminCollectionCommandPort>;

pub(crate) fn selected_payment_admin_collection_command_from_host(
    host: &HostRuntimeContext,
) -> Option<PaymentAdminCollectionCommandRuntime> {
    if let Some(selected) = host.shared_get::<Option<PaymentAdminCollectionCommand>>() {
        return Some(
            selected
                .map(PaymentAdminCollectionCommandRuntime::new)
                .unwrap_or_else(PaymentAdminCollectionCommandRuntime::unavailable),
        );
    }
    host.shared_get::<PaymentCommerceBinding>()
        .and_then(|binding| binding.admin_collection_commands())
        .or_else(|| host.shared_get::<PaymentAdminCollectionCommand>())
        .map(PaymentAdminCollectionCommandRuntime::new)
        .or_else(|| host.shared_get::<PaymentAdminCollectionCommandRuntime>())
        .or_else(|| {
            host.shared_get::<CommercePaymentCommandRuntime>()
                .map(|runtime| runtime.collection_commands)
        })
}

fn detached_payment_admin_collection_command(
    ctx: &Context<'_>,
) -> PaymentAdminCollectionCommandRuntime {
    if let Some(selected) = ctx.data_opt::<Option<PaymentAdminCollectionCommand>>() {
        return selected
            .clone()
            .map(PaymentAdminCollectionCommandRuntime::new)
            .unwrap_or_else(PaymentAdminCollectionCommandRuntime::unavailable);
    }
    ctx.data_opt::<PaymentCommerceBinding>()
        .and_then(|binding| binding.admin_collection_commands())
        .or_else(|| ctx.data_opt::<PaymentAdminCollectionCommand>().cloned())
        .map(PaymentAdminCollectionCommandRuntime::new)
        .or_else(|| {
            ctx.data_opt::<PaymentAdminCollectionCommandRuntime>()
                .cloned()
        })
        .or_else(|| {
            ctx.data_opt::<CommercePaymentCommandRuntime>()
                .map(|runtime| runtime.collection_commands.clone())
        })
        .unwrap_or_else(PaymentAdminCollectionCommandRuntime::unavailable)
}

type PaymentAdminRefundCommand = Arc<dyn PaymentAdminRefundCommandPort>;

pub(crate) fn selected_payment_admin_refund_command_from_host(
    host: &HostRuntimeContext,
) -> Option<PaymentAdminRefundCommandRuntime> {
    if let Some(selected) = host.shared_get::<Option<PaymentAdminRefundCommand>>() {
        return Some(
            selected
                .map(PaymentAdminRefundCommandRuntime::new)
                .unwrap_or_else(PaymentAdminRefundCommandRuntime::unavailable),
        );
    }
    host.shared_get::<PaymentCommerceBinding>()
        .and_then(|binding| binding.admin_refund_commands())
        .or_else(|| host.shared_get::<PaymentAdminRefundCommand>())
        .map(PaymentAdminRefundCommandRuntime::new)
        .or_else(|| host.shared_get::<PaymentAdminRefundCommandRuntime>())
        .or_else(|| {
            host.shared_get::<CommercePaymentCommandRuntime>()
                .map(|runtime| runtime.refund_commands)
        })
}

fn detached_payment_admin_refund_command(ctx: &Context<'_>) -> PaymentAdminRefundCommandRuntime {
    if let Some(selected) = ctx.data_opt::<Option<PaymentAdminRefundCommand>>() {
        return selected
            .clone()
            .map(PaymentAdminRefundCommandRuntime::new)
            .unwrap_or_else(PaymentAdminRefundCommandRuntime::unavailable);
    }
    ctx.data_opt::<PaymentCommerceBinding>()
        .and_then(|binding| binding.admin_refund_commands())
        .or_else(|| ctx.data_opt::<PaymentAdminRefundCommand>().cloned())
        .map(PaymentAdminRefundCommandRuntime::new)
        .or_else(|| ctx.data_opt::<PaymentAdminRefundCommandRuntime>().cloned())
        .or_else(|| {
            ctx.data_opt::<CommercePaymentCommandRuntime>()
                .map(|runtime| runtime.refund_commands.clone())
        })
        .unwrap_or_else(PaymentAdminRefundCommandRuntime::unavailable)
}

pub(crate) fn selected_payment_command_runtime_from_host(
    host: &HostRuntimeContext,
) -> Option<CommercePaymentCommandRuntime> {
    let collection = selected_payment_collection_from_host(host);
    let commands = selected_payment_admin_collection_command_from_host(host);
    let refunds = selected_payment_admin_refund_command_from_host(host);
    if collection.is_none() && commands.is_none() && refunds.is_none() {
        return None;
    }
    Some(CommercePaymentCommandRuntime::new(
        collection.unwrap_or_else(PaymentCollectionRuntime::unavailable),
        commands.unwrap_or_else(PaymentAdminCollectionCommandRuntime::unavailable),
        refunds.unwrap_or_else(PaymentAdminRefundCommandRuntime::unavailable),
    ))
}

pub(crate) fn payment_command_runtime_from_context(
    ctx: &Context<'_>,
) -> CommercePaymentCommandRuntime {
    if let Some(data) = ctx.data_opt::<super::CommerceGraphqlRuntimeData>() {
        return data.payment_command_runtime();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_payment_command_runtime_from_host(inputs.host())
            .unwrap_or_else(CommercePaymentCommandRuntime::unavailable);
    }
    CommercePaymentCommandRuntime::new(
        detached_payment_collection(ctx),
        detached_payment_admin_collection_command(ctx),
        detached_payment_admin_refund_command(ctx),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use rustok_payment_ports::PaymentCollectionStatusRequest;

    #[tokio::test]
    async fn explicit_command_withdrawal_beats_stale_bare_and_aggregate_bindings() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let selected = rustok_payment::in_process_payment_collection_port(db.clone());
        let registry = rustok_payment::providers::PaymentProviderRegistry::with_manual_provider();
        let refund = rustok_payment::in_process_payment_admin_refund_command_port(
            db.clone(),
            registry.clone(),
        );
        let collection_commands = rustok_payment::in_process_payment_admin_collection_command_port(
            db.clone(),
            registry,
            crate::checkout_execution_admission_port(db.clone()),
        );
        let group = CommercePaymentCommandRuntime::new(
            PaymentCollectionRuntime::new(selected.clone()),
            PaymentAdminCollectionCommandRuntime::new(collection_commands.clone()),
            PaymentAdminRefundCommandRuntime::new(refund.clone()),
        );
        let host = HostRuntimeContext::new(db)
            .with_shared_value(group)
            .with_shared_value(selected.clone())
            .with_shared_value(None::<Arc<dyn PaymentCollectionPort>>);
        let chosen = selected_payment_command_runtime_from_host(&host).unwrap();
        assert!(chosen.selected_collection_create_or_reuse_port().is_none());
        assert!(Arc::ptr_eq(
            &chosen.selected_collection_command_port().unwrap(),
            &collection_commands
        ));
        assert!(Arc::ptr_eq(
            &chosen.selected_refund_command_port().unwrap(),
            &refund
        ));
    }

    #[tokio::test]
    async fn withdrawn_collection_status_returns_typed_unavailable() {
        let context = PortContext::new(
            uuid::Uuid::new_v4().to_string(),
            PortActor::system(),
            "en",
            "withdrawn-payment",
        );
        let error = PaymentCollectionRuntime::unavailable()
            .port()
            .read_collection_status(
                context,
                PaymentCollectionStatusRequest {
                    collection_id: uuid::Uuid::new_v4(),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Unavailable);
    }
}
