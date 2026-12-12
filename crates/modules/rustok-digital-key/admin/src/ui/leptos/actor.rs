use leptos::{html, prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};

use crate::{
    i18n::t,
    transport::{self, Scope},
};

#[component]
pub(super) fn ActorName(id: String, locale: String) -> impl IntoView {
    let id = StoredValue::new(id);
    let locale = StoredValue::new(locale);
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let name = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        name.set(None);
        let current = auth.client_scope();
        if !current.is_ready() {
            return;
        }
        let id = id.get_value();
        if let Some(user) = auth.user().get().filter(|user| user.id == id) {
            name.set(
                user.name
                    .and_then(|name| rustok_ui_core::normalize_ui_text(&name)),
            );
            return;
        }
        let (Some(credential), Some(slug)) = (token.get(), tenant.get()) else {
            return;
        };
        let scope = Scope {
            token: credential.clone(),
            tenant: slug.clone(),
            locale: locale.get_value(),
        };
        let auth = auth.clone();
        spawn_local(async move {
            let resolved = transport::actor_name(scope, &id).await;
            if auth.client_scope_untracked() == current
                && token.try_get_untracked().flatten().as_deref() == Some(credential.as_str())
                && tenant.try_get_untracked().flatten().as_deref() == Some(slug.as_str())
                && !name.is_disposed()
            {
                // A directory denial or a removed account leaves the durable ID visible.
                name.set(resolved.ok().flatten());
            }
        });
    });
    view! {
        <span class="break-all" title=move || name.with(|name| name.as_ref().map(|_| id.get_value()))>
            {move || name.get().unwrap_or_else(|| id.get_value())}
        </span>
    }
}

#[component]
pub(super) fn ActorDetails(id: Option<String>, locale: String, label: String) -> impl IntoView {
    let Some(id) = id else {
        return view! { <span class="text-muted-foreground">{label} " · " {t(&locale, "digital-keys-unknownActor", "Not recorded")}</span> }.into_any();
    };
    let details = NodeRef::<html::Details>::new();
    let opened = RwSignal::new(false);
    view! {
        <details node_ref=details on:toggle=move |_| {
            if details.get_untracked().is_some_and(|element| element.open()) { opened.set(true); }
        }>
            <summary class="cursor-pointer">{label}</summary>
            <Show when=move || opened.get()>
                <ActorName id=id.clone() locale=locale.clone() />
            </Show>
        </details>
    }
    .into_any()
}
