use std::sync::Arc;

use async_graphql::Context;
use rustok_api::{HostRuntimeContext, graphql::GraphqlRuntimeInputs};
use rustok_payment_ports::{
    PaymentAdminReadPort, PaymentAdminReadRuntime, PaymentCartReadPort, PaymentCartReadRuntime,
    PaymentCommerceBinding, PaymentOrderReadPort, PaymentOrderReadRuntime,
};

/// Three independent selected Payment read capabilities, never native construction.
#[derive(Clone)]
pub struct CommercePaymentReadRuntime {
    admin_reads: PaymentAdminReadRuntime,
    order_reads: PaymentOrderReadRuntime,
    cart_reads: PaymentCartReadRuntime,
}

impl CommercePaymentReadRuntime {
    pub fn new(
        admin_reads: PaymentAdminReadRuntime,
        order_reads: PaymentOrderReadRuntime,
        cart_reads: PaymentCartReadRuntime,
    ) -> Self {
        Self {
            admin_reads,
            order_reads,
            cart_reads,
        }
    }

    pub fn unavailable() -> Self {
        Self::new(
            PaymentAdminReadRuntime::unavailable(),
            PaymentOrderReadRuntime::unavailable(),
            PaymentCartReadRuntime::unavailable(),
        )
    }

    pub fn admin_read_port(&self) -> Arc<dyn PaymentAdminReadPort> {
        self.admin_reads.read_port()
    }

    pub fn selected_admin_read_port(&self) -> Option<Arc<dyn PaymentAdminReadPort>> {
        self.admin_reads.selected_read_port()
    }

    pub fn order_read_port(&self) -> Arc<dyn PaymentOrderReadPort> {
        self.order_reads.read_port()
    }

    pub fn selected_order_read_port(&self) -> Option<Arc<dyn PaymentOrderReadPort>> {
        self.order_reads.selected_read_port()
    }

    pub fn cart_read_port(&self) -> Arc<dyn PaymentCartReadPort> {
        self.cart_reads.read_port()
    }

    pub fn selected_cart_read_port(&self) -> Option<Arc<dyn PaymentCartReadPort>> {
        self.cart_reads.selected_read_port()
    }
}

type PaymentAdminRead = Arc<dyn PaymentAdminReadPort>;

pub(crate) fn selected_payment_admin_read_from_host(
    host: &HostRuntimeContext,
) -> Option<PaymentAdminReadRuntime> {
    if let Some(selected) = host.shared_get::<Option<PaymentAdminRead>>() {
        return Some(
            selected
                .map(PaymentAdminReadRuntime::new)
                .unwrap_or_else(PaymentAdminReadRuntime::unavailable),
        );
    }
    host.shared_get::<PaymentCommerceBinding>()
        .and_then(|binding| binding.admin_read())
        .or_else(|| host.shared_get::<PaymentAdminRead>())
        .map(PaymentAdminReadRuntime::new)
        .or_else(|| host.shared_get::<PaymentAdminReadRuntime>())
        .or_else(|| {
            host.shared_get::<CommercePaymentReadRuntime>()
                .map(|runtime| runtime.admin_reads)
        })
}

fn detached_payment_admin_read(ctx: &Context<'_>) -> PaymentAdminReadRuntime {
    if let Some(selected) = ctx.data_opt::<Option<PaymentAdminRead>>() {
        return selected
            .clone()
            .map(PaymentAdminReadRuntime::new)
            .unwrap_or_else(PaymentAdminReadRuntime::unavailable);
    }
    ctx.data_opt::<PaymentCommerceBinding>()
        .and_then(|binding| binding.admin_read())
        .or_else(|| ctx.data_opt::<PaymentAdminRead>().cloned())
        .map(PaymentAdminReadRuntime::new)
        .or_else(|| ctx.data_opt::<PaymentAdminReadRuntime>().cloned())
        .or_else(|| {
            ctx.data_opt::<CommercePaymentReadRuntime>()
                .map(|runtime| runtime.admin_reads.clone())
        })
        .unwrap_or_else(PaymentAdminReadRuntime::unavailable)
}

type PaymentOrderRead = Arc<dyn PaymentOrderReadPort>;

pub(crate) fn selected_payment_order_read_from_host(
    host: &HostRuntimeContext,
) -> Option<PaymentOrderReadRuntime> {
    if let Some(selected) = host.shared_get::<Option<PaymentOrderRead>>() {
        return Some(
            selected
                .map(PaymentOrderReadRuntime::new)
                .unwrap_or_else(PaymentOrderReadRuntime::unavailable),
        );
    }
    host.shared_get::<PaymentCommerceBinding>()
        .and_then(|binding| binding.order_read())
        .or_else(|| host.shared_get::<PaymentOrderRead>())
        .map(PaymentOrderReadRuntime::new)
        .or_else(|| host.shared_get::<PaymentOrderReadRuntime>())
        .or_else(|| {
            host.shared_get::<CommercePaymentReadRuntime>()
                .map(|runtime| runtime.order_reads)
        })
}

fn detached_payment_order_read(ctx: &Context<'_>) -> PaymentOrderReadRuntime {
    if let Some(selected) = ctx.data_opt::<Option<PaymentOrderRead>>() {
        return selected
            .clone()
            .map(PaymentOrderReadRuntime::new)
            .unwrap_or_else(PaymentOrderReadRuntime::unavailable);
    }
    ctx.data_opt::<PaymentCommerceBinding>()
        .and_then(|binding| binding.order_read())
        .or_else(|| ctx.data_opt::<PaymentOrderRead>().cloned())
        .map(PaymentOrderReadRuntime::new)
        .or_else(|| ctx.data_opt::<PaymentOrderReadRuntime>().cloned())
        .or_else(|| {
            ctx.data_opt::<CommercePaymentReadRuntime>()
                .map(|runtime| runtime.order_reads.clone())
        })
        .unwrap_or_else(PaymentOrderReadRuntime::unavailable)
}

type PaymentCartRead = Arc<dyn PaymentCartReadPort>;

pub(crate) fn selected_payment_cart_read_from_host(
    host: &HostRuntimeContext,
) -> Option<PaymentCartReadRuntime> {
    if let Some(selected) = host.shared_get::<Option<PaymentCartRead>>() {
        return Some(
            selected
                .map(PaymentCartReadRuntime::new)
                .unwrap_or_else(PaymentCartReadRuntime::unavailable),
        );
    }
    host.shared_get::<PaymentCommerceBinding>()
        .and_then(|binding| binding.cart_read())
        .or_else(|| host.shared_get::<PaymentCartRead>())
        .map(PaymentCartReadRuntime::new)
        .or_else(|| host.shared_get::<PaymentCartReadRuntime>())
        .or_else(|| {
            host.shared_get::<CommercePaymentReadRuntime>()
                .map(|runtime| runtime.cart_reads)
        })
}

fn detached_payment_cart_read(ctx: &Context<'_>) -> PaymentCartReadRuntime {
    if let Some(selected) = ctx.data_opt::<Option<PaymentCartRead>>() {
        return selected
            .clone()
            .map(PaymentCartReadRuntime::new)
            .unwrap_or_else(PaymentCartReadRuntime::unavailable);
    }
    ctx.data_opt::<PaymentCommerceBinding>()
        .and_then(|binding| binding.cart_read())
        .or_else(|| ctx.data_opt::<PaymentCartRead>().cloned())
        .map(PaymentCartReadRuntime::new)
        .or_else(|| ctx.data_opt::<PaymentCartReadRuntime>().cloned())
        .or_else(|| {
            ctx.data_opt::<CommercePaymentReadRuntime>()
                .map(|runtime| runtime.cart_reads.clone())
        })
        .unwrap_or_else(PaymentCartReadRuntime::unavailable)
}

pub(crate) fn selected_payment_read_runtime_from_host(
    host: &HostRuntimeContext,
) -> Option<CommercePaymentReadRuntime> {
    let admin = selected_payment_admin_read_from_host(host);
    let order = selected_payment_order_read_from_host(host);
    let cart = selected_payment_cart_read_from_host(host);
    if admin.is_none() && order.is_none() && cart.is_none() {
        return None;
    }
    Some(CommercePaymentReadRuntime::new(
        admin.unwrap_or_else(PaymentAdminReadRuntime::unavailable),
        order.unwrap_or_else(PaymentOrderReadRuntime::unavailable),
        cart.unwrap_or_else(PaymentCartReadRuntime::unavailable),
    ))
}

pub(crate) fn payment_read_runtime_from_context(ctx: &Context<'_>) -> CommercePaymentReadRuntime {
    if let Some(data) = ctx.data_opt::<super::CommerceGraphqlRuntimeData>() {
        return data.payment_read_runtime();
    }
    if let Some(inputs) = ctx.data_opt::<GraphqlRuntimeInputs>() {
        return selected_payment_read_runtime_from_host(inputs.host())
            .unwrap_or_else(CommercePaymentReadRuntime::unavailable);
    }
    CommercePaymentReadRuntime::new(
        detached_payment_admin_read(ctx),
        detached_payment_order_read(ctx),
        detached_payment_cart_read(ctx),
    )
}
