use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Select, SelectOption, Size};

use crate::i18n::t;
use crate::transport::access_signing::{
    AccessSigningSelection, activate_access_signing, review_access_signing,
};
use crate::ui::components::Button;

#[component]
pub(super) fn AccessSigningPanel() -> impl IntoView {
    let locale = StoredValue::new(use_context::<UiRouteContext>().unwrap_or_default().locale);
    let label = move |key: &str, fallback: &str| {
        locale.with_value(|locale| t(locale.as_deref(), key, fallback))
    };
    let token = use_token();
    let tenant = use_tenant();
    let revision = RwSignal::new(0u64);
    let selected = RwSignal::new(String::new());
    let pending = RwSignal::new(None::<AccessSigningSelection>);
    let status = LocalResource::new(move || {
        revision.track();
        let token = token.get();
        let tenant = tenant.get();
        async move {
            let response = review_access_signing(None, token.clone(), tenant.clone()).await;
            (token, tenant, response)
        }
    });
    let activate = Action::new(move |selection: &AccessSigningSelection| {
        let selection = selection.clone();
        let token = token.get_untracked();
        let tenant = tenant.get_untracked();
        async move {
            let outcome =
                activate_access_signing(selection.clone(), token.clone(), tenant.clone()).await;
            (selection, token, tenant, outcome)
        }
    });
    let preflight = LocalResource::new(move || {
        let selection = pending.get();
        let token = token.get();
        let tenant = tenant.get();
        async move {
            let selection = selection?;
            let response =
                review_access_signing(Some(selection.clone()), token.clone(), tenant.clone()).await;
            let result = response.ok().flatten();
            let arguments = result
                .as_ref()
                .and_then(|result| result.reviewed_arguments(&selection));
            let can_activate =
                result.is_some_and(|result| result.dev_access_jwt_activation_available);
            Some((selection, token, tenant, arguments, can_activate))
        }
    });
    let refresh = move |_| {
        activate.clear();
        selected.set(String::new());
        pending.set(None);
        revision.update(|value| *value = value.saturating_add(1));
    };
    view! {
        <Suspense fallback=|| ()>
            {move || {
                let (observed_token, observed_tenant, response) = status.get()?;
                if observed_token != token.get() || observed_tenant != tenant.get() {
                    return None;
                }
                let observation = response.ok()??.access_jwt_signing_status?;
                let generation = StoredValue::new(observation.generation);
                let signer = observation.signer;
                Some(view! {
                    <section class="space-y-3 rounded-lg border p-4">
                        <div class="flex flex-wrap items-center justify-between gap-2">
                            <h3 class="font-semibold">{label("signing.title", "Host access-token signing")}</h3>
                            <Button disabled=Signal::derive(move || activate.pending().get()) on_click=Callback::new(refresh)>{label("signing.refresh", "Refresh status")}</Button>
                        </div>
                        {signer.map(|signer| {
                            let signing_label = format!("{} · {} · {}", signer.algorithm, signer.kid, generation.get_value());
                            let has_keys = !signer.verification_only.is_empty();
                            let choices = std::iter::once(SelectOption::new("", label("signing.choose", "Select a key")))
                                .chain(signer.verification_only.into_iter().map(|key| {
                                    let name = format!("{} · {}", key.algorithm, key.kid);
                                    SelectOption::new(key.kid, name)
                                }))
                                .collect::<Vec<_>>();
                            view! {
                                <p class="text-sm">{label("signing.active", "Active signer / generation")}: <code>{signing_label}</code></p>
                                {if has_keys {
                                    view! {
                                        <label class="block text-sm">
                                            {label("signing.candidate", "Verification key to check")}
                                            <Select size=Size::Sm class="mt-1 block w-full"
                                                options=Signal::derive(move || choices.clone())
                                                value=selected.read_only()
                                                disabled=Signal::derive(move || activate.pending().get())
                                                on_change=Callback::new(move |kid| {
                                                    pending.set(None);
                                                    selected.set(kid);
                                                })
                                            />
                                        </label>
                                        <Button disabled=Signal::derive(move || selected.with(String::is_empty) || activate.pending().get())
                                            on_click=Callback::new(move |_| pending.set(Some(AccessSigningSelection {
                                                generation: generation.get_value(),
                                                kid: selected.get_untracked(),
                                            })))>
                                            {label("signing.check", "Check key")}
                                        </Button>
                                        <Suspense fallback=move || view! { <p role="status">{label("signing.checking", "Checking key…")}</p> }>
                                            {move || {
                                                let (reviewed, checked_token, checked_tenant, args, can_activate) = preflight.get().flatten()?;
                                                let selected_key = pending.get()?;
                                                if checked_token != token.get() || checked_tenant != tenant.get()
                                                    || reviewed.kid != selected_key.kid
                                                    || reviewed.generation != selected_key.generation {
                                                    return None;
                                                }
                                                Some(if let Some(args) = args {
                                                    let activate_selection = reviewed.clone();
                                                    let blocked_selection = reviewed.clone();
                                                    let blocked = Signal::derive(move || {
                                                        activate.pending().get()
                                                            || activate.value().get().is_some_and(|(previous, previous_token, previous_tenant, _)| {
                                                                previous.generation == blocked_selection.generation && previous.kid == blocked_selection.kid
                                                                    && previous_token == token.get() && previous_tenant == tenant.get()
                                                            })
                                                    });
                                                    view! {
                                                        <p class="text-sm">{label("signing.arguments", "Arguments for the local activation command")}</p>
                                                        <code class="break-all">{args}</code>
                                                        {can_activate.then(|| view! {
                                                            <div>
                                                                <Button disabled=blocked
                                                                    on_click=Callback::new(move |_| {
                                                                        if !blocked.get_untracked() {
                                                                            activate.dispatch(activate_selection.clone());
                                                                        }
                                                                    })>
                                                                    {label("signing.activate", "Activate on local dev server")}
                                                                </Button>
                                                                <Show when=move || activate.pending().get()>
                                                                    <p role="status">{label("signing.activating", "Waiting for the server to confirm…")}</p>
                                                                </Show>
                                                                {move || {
                                                                    if activate.pending().get() { return None; }
                                                                    let (attempted, checked_token, checked_tenant, outcome) = activate.value().get()?;
                                                                    if checked_token != token.get() || checked_tenant != tenant.get()
                                                                        || attempted.kid != reviewed.kid || attempted.generation != reviewed.generation {
                                                                        return None;
                                                                    }
                                                                    Some(view! { <p role="status">{match outcome.as_str() {
                                                                        "locally_active" => label("signing.activated", "The server confirmed activation. Refresh to see the new active signer."),
                                                                        "not_started" => label("signing.notStarted", "The activation did not start. Refresh and check the key again."),
                                                                        _ => label("signing.unknown", "Activation was not confirmed. Refresh status before trying again."),
                                                                    }}</p> })
                                                                }}
                                                            </div>
                                                        })}
                                                    }.into_any()
                                                } else {
                                                    view! { <p role="status">{label("signing.notReady", "The key is not ready to activate, or the check could not be confirmed.")}</p> }.into_any()
                                                })
                                            }}
                                        </Suspense>
                                    }.into_any()
                                } else {
                                    view! { <p class="text-sm">{label("signing.noKeys", "No verification-only keys are available.")}</p> }.into_any()
                                }}
                            }.into_any()
                        }).unwrap_or_else(|| view! { <p role="status">{label("signing.unavailable", "This server has no confirmed active signer.")}</p> }.into_any())}
                        <a class="text-sm underline"
                            href="https://github.com/RusTokRs/RusTok/blob/main/crates/modules/rustok-auth/docs/README.md#activating-a-prepared-access-key-on-one-development-host">
                            {label("signing.guide", "Local activation instructions")}
                        </a>
                    </section>
                })
            }}
        </Suspense>
    }
}
