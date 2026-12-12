use leptos::{html, prelude::*};
use rustok_ui_core::{UiEnabledModules, UiRouteContext};

use crate::i18n::t;

mod accounting;
mod actor;
mod inventory;
mod key_code;
mod orders;

#[component]
pub fn DigitalKeyAdmin() -> impl IntoView {
    let locale = use_context::<UiRouteContext>()
        .and_then(|route| route.locale)
        .unwrap_or_else(|| "en".into());
    let enabled = use_context::<UiEnabledModules>();
    let accounting_available = enabled
        .as_ref()
        .is_some_and(|modules| modules.0.contains("accounting"));
    let annotations_available =
        accounting_available && enabled.is_some_and(|modules| modules.0.contains("flex"));
    view! {
        <div class="space-y-6 p-4 md:p-6">
            <h1 class="text-2xl font-semibold">{t(&locale, "digital-keys-inventory", "Digital keys")}</h1>
            <inventory::Inventory locale=locale.clone() />
            <orders::Orders locale=locale.clone() />
            {accounting_available.then(|| view! { <accounting::PostMovement locale=locale.clone() /> })}
            {accounting_available.then(|| view! { <AccountingSection locale=locale flex_enabled=annotations_available /> })}
        </div>
    }
}

#[component]
fn AccountingSection(locale: String, flex_enabled: bool) -> impl IntoView {
    let details = NodeRef::<html::Details>::new();
    let opened = RwSignal::new(false);
    let summary = t(&locale, "digital-keys-title", "Digital key accounting");
    view! {
        <details class="rounded-lg border p-4" node_ref=details on:toggle=move |_| {
            if details.get_untracked().is_some_and(|element| element.open()) {
                opened.set(true);
            }
        }>
            <summary class="cursor-pointer font-medium">{summary}</summary>
            <Show when=move || opened.get()>
                <accounting::Accounting locale=locale.clone() flex_enabled=flex_enabled />
            </Show>
        </details>
    }
}
