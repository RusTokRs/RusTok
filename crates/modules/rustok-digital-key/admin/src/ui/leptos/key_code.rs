use leptos::{prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_leptos::{
    Dialog, DialogClose, DialogContent, DialogPortal, DialogTitle, DialogTrigger,
};

use crate::{
    i18n::t,
    transport::{self, ImportError, Scope},
};

#[component]
pub(super) fn KeyCode(id: String, allowed: bool, locale: String) -> impl IntoView {
    let masked = t(&locale, "digital-keys-maskedCode", "Hidden key code");
    view! {
        <div class="flex items-center gap-2">
            <span class="font-mono" aria-label=masked>"********"</span>
            {allowed.then(|| uuid::Uuid::parse_str(&id).ok()).flatten().map(|id| view! {
                <RevealCode id=id locale=locale />
            })}
        </div>
    }
}

#[component]
fn RevealCode(id: uuid::Uuid, locale: String) -> impl IntoView {
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let locale = StoredValue::new(locale);
    let text = move |key, fallback| locale.with_value(|locale| t(locale, key, fallback));
    let open = RwSignal::new(false);
    let result = RwSignal::new(None::<Result<String, ImportError>>);
    let revision = RwSignal::new(0_u64);
    let current_scope = Memo::new(move |_| auth.client_scope());
    Effect::new(move |_| {
        current_scope.track();
        token.track();
        tenant.track();
        open.set(false);
        result.set(None);
        revision.update(|value| *value = value.wrapping_add(1));
    });

    let change_open = Callback::new(move |next| {
        revision.update(|value| *value = value.wrapping_add(1));
        result.set(None);
        open.set(next);
        if !next {
            return;
        }
        let session = current_scope.get_untracked();
        let (Some(token), Some(slug)) = (token.get_untracked(), tenant.get_untracked()) else {
            result.set(Some(Err(ImportError::Denied)));
            return;
        };
        if !session.is_ready() {
            result.set(Some(Err(ImportError::Denied)));
            return;
        }
        let stamp = revision.get_untracked();
        let scope = Scope {
            token,
            tenant: slug,
            locale: locale.get_value(),
        };
        spawn_local(async move {
            let response = transport::reveal_unit(&scope, id).await;
            if revision.try_get_untracked() == Some(stamp)
                && open.try_get_untracked() == Some(true)
                && current_scope.try_get_untracked() == Some(session)
            {
                result.set(Some(response));
            }
        });
    });

    view! {
        <Dialog open=Signal::derive(move || open.get()) on_open_change=change_open>
            <DialogTrigger class="rounded border px-2 py-1 text-sm">{text("digital-keys-revealCode", "Reveal code")}</DialogTrigger>
            <DialogPortal>
                <DialogContent>
                    <DialogTitle>{text("digital-keys-keyCode", "Key code")}</DialogTitle>
                    {move || match result.get() {
                        None => view! { <p role="status">{text("digital-keys-loadingCode", "Loading code…")}</p> }.into_any(),
                        Some(Ok(secret)) => view! { <code class="break-all">{secret}</code> }.into_any(),
                        Some(Err(_)) => view! { <p role="alert">{text("digital-keys-revealFailed", "The code could not be revealed.")}</p> }.into_any(),
                    }}
                    <DialogClose class="rounded border px-3 py-2">{text("digital-keys-hideCode", "Hide code")}</DialogClose>
                </DialogContent>
            </DialogPortal>
        </Dialog>
    }
}
