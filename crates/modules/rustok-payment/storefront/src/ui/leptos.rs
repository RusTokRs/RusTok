use leptos::prelude::*;
use rustok_ui_core::UiRouteContext;

use crate::core::{
    PaymentCollectionActionLabels, PaymentCollectionCardData, PaymentCollectionCardLabels,
    build_payment_collection_card_view_model, payment_collection_action_label,
};
use crate::i18n::t;
use crate::transport::{PaymentCollectionCreateRequest, build_payment_collection_create_request};

#[component]
pub fn PaymentView() -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let locale = locale.as_deref();
    let payment_collection = None;
    let labels = PaymentCollectionCardLabels {
        badge: t(locale, "payment.collection.badge", "Payment"),
        module_ownership: t(
            locale,
            "payment.collection.moduleOwnership",
            "Payment collection presentation stays in payment-owned UI.",
        ),
        empty_id: t(
            locale,
            "payment.collection.emptyId",
            "No payment collection",
        ),
        empty_status: t(locale, "payment.collection.emptyStatus", "Not started"),
    };

    view! {
        <PaymentCollectionCard
            payment_collection
            labels
        />
    }
}

#[component]
pub fn PaymentCollectionCard(
    payment_collection: Option<PaymentCollectionCardData>,
    labels: PaymentCollectionCardLabels,
) -> impl IntoView {
    let view_model = build_payment_collection_card_view_model(payment_collection, &labels);

    view! {
        <article class="rounded-2xl border border-dashed border-border p-5">
            <div class="text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">
                {labels.badge}
            </div>
            <p class="mt-2 text-sm text-muted-foreground">
                {labels.module_ownership}
            </p>
            <div class="mt-4 text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">
                {view_model.summary()}
            </div>
        </article>
    }
}

#[component]
pub fn PaymentCheckoutReceiptStatus(status: String) -> impl IntoView {
    view! { <PaymentCheckoutStatusCard status /> }
}

/// Show the Payment owner's collection status, without promising a payment method or capture.
#[component]
pub fn PaymentCheckoutStatusCard(status: String, #[prop(optional)] explain: bool) -> impl IntoView {
    let route = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route.locale.as_deref();
    let label = t(locale, "payment-receipt-status", "Payment status");
    let (key, fallback) = match status.as_str() {
        "pending" => ("payment-receipt-pending", "Awaiting payment"),
        "authorized" => (
            "payment-receipt-authorized",
            "Payment authorized, not captured",
        ),
        "captured" => ("payment-receipt-captured", "Payment marked as captured"),
        "cancelled" => ("payment-receipt-cancelled", "Payment cancelled"),
        _ => ("payment-receipt-unknown", "Payment status not confirmed"),
    };
    let value = t(locale, key, fallback);
    view! {
        <article class="rounded-2xl border border-border bg-card p-5 sm:p-6">
            <h3 class="text-sm text-muted-foreground">{label}</h3>
            <p class="mt-1 font-semibold text-foreground">{value}</p>
            {explain.then(|| view! {
                <p class="mt-2 text-sm text-muted-foreground">
                    {t(locale, "payment-checkout-statusNote", "This page does not ask for payment details. The status reflects what the store has recorded.")}
                </p>
            })}
        </article>
    }
}

#[component]
pub fn PaymentCollectionActionButton(
    cart_id: String,
    busy: ReadSignal<bool>,
    labels: PaymentCollectionActionLabels,
    on_create_payment_collection: Callback<PaymentCollectionCreateRequest>,
) -> impl IntoView {
    view! {
        <button
            type="button"
            class="inline-flex items-center justify-center rounded-full border border-border px-4 py-2 text-sm font-medium text-card-foreground transition hover:bg-muted disabled:cursor-not-allowed disabled:opacity-60"
            disabled=move || busy.get()
            on:click={
                let cart_id = cart_id.clone();
                move |_| {
                    on_create_payment_collection.run(build_payment_collection_create_request(cart_id.clone()))
                }
            }
        >
            {move || payment_collection_action_label(busy.get(), &labels)}
        </button>
    }
}
