use crate::{
    model::Workspace,
    transport::{self, Scope},
};
use leptos::task::spawn_local;
use leptos::{html, prelude::*};
use leptos_ui_routing::use_route_locale;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_leptos::Button;

use crate::i18n::t;

mod accounting;
mod actor;
mod inventory;
mod key_code;
mod orders;

#[component]
pub fn DigitalKeyAdmin() -> impl IntoView {
    let locale = use_route_locale();
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let generation = Memo::new(move |_| auth.client_scope().generation);
    let access = RwSignal::new(None::<Result<Workspace, ()>>);
    let reload = RwSignal::new(0_u64);
    let revision = RwSignal::new(0_u64);
    let stock = RwSignal::new(0_u64);
    let journal = RwSignal::new(0_u64);
    let journal_focus = RwSignal::new(None::<crate::model::JournalFocus>);
    let show_journal = Memo::new(move |_| {
        access
            .get()
            .and_then(Result::ok)
            .is_some_and(|access| access.can_read_journal)
    });
    Effect::new(move |_| {
        if !show_journal.get() {
            journal_focus.set(None);
        }
    });
    let refresh = move || reload.update(|n| *n = n.wrapping_add(1));
    #[cfg(target_arch = "wasm32")]
    Effect::new(move |_| {
        let listener =
            leptos::leptos_dom::helpers::window_event_listener(leptos::ev::focus, move |_| {
                refresh()
            });
        on_cleanup(move || listener.remove());
    });

    Effect::new(move |_| {
        generation.track();
        token.track();
        tenant.track();
        access.set(None);
        journal_focus.set(None);
    });
    Effect::new(move |_| {
        reload.track();
        let session = generation.get();
        revision.update_untracked(|n| *n = n.wrapping_add(1));
        let stamp = revision.get_untracked();
        let (Some(token), Some(slug)) = (token.get(), tenant.get()) else {
            return;
        };
        let scope = Scope {
            token,
            tenant: slug,
            locale: locale.get().unwrap_or_else(|| "en".into()),
        };
        spawn_local(async move {
            let response = transport::workspace(&scope).await.map_err(|_| ());
            if revision.try_get_untracked() == Some(stamp)
                && generation.try_get_untracked() == Some(session)
                && tenant.try_get_untracked().flatten().as_ref() == Some(&scope.tenant)
                && access.try_get_untracked() != Some(Some(response))
            {
                access.set(Some(response));
            }
        });
    });
    let stock_access = Memo::new(move |_| {
        access
            .get()
            .map(|result| result.map(|a| (a.can_receive, a.can_reveal)))
    });
    let order_access = Memo::new(move |_| access.get().and_then(Result::ok).map(|a| a.can_decide));
    let manual_refresh = RwSignal::new(0_u64);
    let stock_changed = Callback::new(move |()| stock.update(|n| *n = n.wrapping_add(1)));
    let posted = Callback::new(move |()| journal.update(|n| *n = n.wrapping_add(1)));
    view! {
        <div class="space-y-6 p-4 md:p-6">
            {move || {
                let language = locale.get().unwrap_or_else(|| "en".into());
                view! {
                    <div class="flex flex-wrap items-center justify-between gap-2">
                        <h1 class="text-2xl font-semibold">{t(&language, "digital-keys-inventory", "Digital keys")}</h1>
                        <Button on_click=Box::new(move || {refresh(); stock_changed.run(()); manual_refresh.update(|n| *n = n.wrapping_add(1));})>
                            {t(&language, "digital-keys-refresh", "Refresh")}
                        </Button>
                    </div>
                }
            }}
            {move || {
                let locale = locale.get().unwrap_or_else(|| "en".into());
                match stock_access.get() {
                    None => view! { <p role="status">{t(&locale,"digital-keys-loadingKeys","Loading keys…")}</p> }.into_any(),
                    Some(Err(())) => view! { <p role="alert">{t(&locale,"digital-keys-unavailable","Digital Keys is unavailable.")}</p> }.into_any(),
                    Some(Ok((can_receive, reveal_allowed))) => view! {
                        <inventory::Inventory locale=locale can_receive=can_receive reveal_allowed=reveal_allowed stock=stock show_journal=show_journal journal=journal journal_focus=journal_focus />
                    }.into_any()
                }
            }}
            {move || order_access.get().map(|can_decide| view! {
                <orders::Orders locale=locale.get().unwrap_or_else(|| "en".into()) can_decide=can_decide stock_changed=stock_changed refresh=manual_refresh />
            })}
            {move || access.get().and_then(Result::ok).map(|access| {
                let locale = locale.get().unwrap_or_else(|| "en".into());
                view! {
                    {access.can_post.then(|| view! { <accounting::PostMovement locale=locale.clone() posted=posted /> })}
                    {access.can_read_journal.then(|| view! { <AccountingSection locale=locale access=access revision=journal focus=journal_focus /> })}
                }
            })}
        </div>
    }
}

#[component]
fn AccountingSection(
    locale: String,
    access: Workspace,
    revision: RwSignal<u64>,
    focus: RwSignal<Option<crate::model::JournalFocus>>,
) -> impl IntoView {
    let details = NodeRef::<html::Details>::new();
    let opened = RwSignal::new(false);
    Effect::new(move |_| {
        if let (Some(_), Some(element)) = (focus.get(), details.get()) {
            element.set_open(true);
            opened.set(true);
        }
    });
    let summary = t(&locale, "digital-keys-title", "Digital key accounting");
    view! {
        <details id="digital-key-journal" class="rounded-lg border p-4" node_ref=details on:toggle=move |_| {
            if details.get_untracked().is_some_and(|element| element.open()) {
                opened.set(true);
            }
        }>
            <summary class="cursor-pointer font-medium">{summary}</summary>
            <Show when=move || opened.get()>
                <accounting::Accounting locale=locale.clone() access=access revision=revision focus=focus />
            </Show>
        </details>
    }
}
