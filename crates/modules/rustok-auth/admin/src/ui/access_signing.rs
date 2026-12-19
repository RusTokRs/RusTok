use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Select, SelectOption, Size};

use crate::i18n::t;
use crate::transport::access_signing::{
    AccessSigningSelection, AccessSigningStatus, activate_access_signing, review_access_signing,
};
use crate::ui::components::Button;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReviewIntent {
    attempt: u64,
    selection: AccessSigningSelection,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SigningOperation {
    Idle,
    Checking(ReviewIntent),
    Checked(ReviewIntent, Option<String>, bool),
    Activating(ReviewIntent),
    Settled(String),
}

impl SigningOperation {
    fn blocks_selection(&self) -> bool {
        matches!(self, Self::Activating(_) | Self::Settled(_))
    }

    fn can_check(&self) -> bool {
        matches!(self, Self::Idle | Self::Checked(..))
    }

    fn accepts_review(&self, intent: &ReviewIntent) -> bool {
        matches!(self, Self::Checking(current) if current == intent)
    }
}

#[component]
pub(super) fn AccessSigningPanel(scope_current: Signal<bool>) -> impl IntoView {
    let locale = StoredValue::new(use_context::<UiRouteContext>().unwrap_or_default().locale);
    let label = move |key: &str, fallback: &str| {
        locale.with_value(|locale| t(locale.as_deref(), key, fallback))
    };
    let token = use_token();
    let tenant = use_tenant();
    // The surrounding workspace already fences the ready Auth generation and
    // tenant/session identity. Never serialize bearer credentials in a Resource.
    let status = Resource::new_blocking(
        move || (scope_current.get(), token.get(), tenant.get()),
        move |(current, token, tenant)| async move {
            if !current || token.is_none() || tenant.is_none() {
                return None;
            }
            // Lack of host authority must not disclose host metadata, including
            // whether a signer or activation control exists. GraphQL denial and
            // an unavailable review are deliberately not treated as observations.
            review_access_signing(None, token, tenant)
                .await
                .ok()
                .flatten()
                .and_then(|review| review.access_jwt_signing_status)
        },
    );
    let current_status = Signal::derive(move || {
        if !scope_current.get() {
            return None;
        }
        status.get().flatten()
    });
    let selected = RwSignal::new(String::new());
    let attempt = RwSignal::new(0_u64);
    let operation = RwSignal::new(SigningOperation::Idle);

    // In a scriptless document the read is useful, but the mutation controls
    // must not pretend to be actionable. Hydration/CSR enables them on mount.
    let interactive = RwSignal::new(false);
    #[cfg(target_arch = "wasm32")]
    Effect::new(move |_| interactive.set(true));

    let current_credentials = move || {
        if scope_current.try_get_untracked() != Some(true) {
            return None;
        }
        let token = token.try_get_untracked().flatten()?;
        let tenant = tenant.try_get_untracked().flatten()?;
        if token.is_empty() || tenant.trim().is_empty() {
            return None;
        }
        Some((token, tenant))
    };

    let check = Callback::new(move |_| {
        if interactive.try_get_untracked() != Some(true)
            || !operation
                .try_get_untracked()
                .is_some_and(|state| state.can_check())
        {
            return;
        }
        let Some(credentials) = current_credentials() else {
            return;
        };
        let Some(selection) = current_status
            .try_get_untracked()
            .flatten()
            .and_then(|status| status.selection_for(&selected.get_untracked()))
        else {
            return;
        };
        let Some(next) = attempt.get_untracked().checked_add(1) else {
            return;
        };
        let intent = ReviewIntent {
            attempt: next,
            selection,
        };
        attempt.set(next);
        operation.set(SigningOperation::Checking(intent.clone()));
        spawn_local(async move {
            let result = review_access_signing(
                Some(intent.selection.clone()),
                Some(credentials.0.clone()),
                Some(credentials.1.clone()),
            )
            .await;
            if current_credentials().as_ref() != Some(&credentials)
                || !operation
                    .try_get_untracked()
                    .is_some_and(|state| state.accepts_review(&intent))
                || current_status
                    .try_get_untracked()
                    .flatten()
                    .and_then(|status| status.selection_for(&selected.get_untracked()))
                    .as_ref()
                    != Some(&intent.selection)
            {
                return;
            }
            let (arguments, available) = result.ok().flatten().map_or((None, false), |review| {
                let args = review.reviewed_arguments(&intent.selection);
                let available = args.is_some() && review.dev_access_jwt_activation_available;
                (args, available)
            });
            operation.set(SigningOperation::Checked(intent, arguments, available));
        });
    });

    let activate = Callback::new(move |rendered: ReviewIntent| {
        if interactive.try_get_untracked() != Some(true) {
            return;
        }
        let Some(credentials) = current_credentials() else {
            return;
        };
        let Some(SigningOperation::Checked(intent, Some(_), true)) = operation.try_get_untracked()
        else {
            return;
        };
        // Bind the actual rendered button to its own review, not just the
        // currently available review. A queued old callback cannot borrow it.
        if rendered != intent
            || current_status
                .try_get_untracked()
                .flatten()
                .and_then(|status| status.selection_for(&selected.get_untracked()))
                .as_ref()
                != Some(&intent.selection)
        {
            return;
        }
        operation.set(SigningOperation::Activating(intent.clone()));
        spawn_local(async move {
            let outcome = activate_access_signing(
                intent.selection.clone(),
                Some(credentials.0.clone()),
                Some(credentials.1.clone()),
            )
            .await;
            if current_credentials().as_ref() != Some(&credentials)
                || operation.try_get_untracked() != Some(SigningOperation::Activating(intent))
            {
                return;
            }
            // Every outcome, even not_started, retires ALL key choices until
            // a new document obtains an authoritative observation. No replay.
            operation.set(SigningOperation::Settled(outcome));
        });
    });

    view! {
        <Suspense fallback=|| ()>
            {move || {
                let observation: AccessSigningStatus = current_status.get()?;
                let generation = observation.generation.clone();
                let candidates = observation.signer.as_ref().map(|signer| {
                    signer.verification_only.iter()
                        .filter(|key| observation.selection_for(&key.kid).is_some())
                        .map(|key| SelectOption::new(
                            key.kid.clone(), format!("{} · {}", key.algorithm, key.kid),
                        ))
                        .collect::<Vec<_>>()
                }).unwrap_or_default();
                let has_keys = !candidates.is_empty();
                let choices = std::iter::once(SelectOption::new("", label("signing.choose", "Select a key")))
                    .chain(candidates).collect::<Vec<_>>();
                let signer = observation.signer;
                Some(view! {
                    <section class="space-y-3 rounded-lg border p-4">
                        <div class="flex flex-wrap items-center justify-between gap-2">
                            <h3 class="font-semibold">{label("signing.title", "Host access-token signing")}</h3>
                            <Show when=move || !operation.with(|state| matches!(state, SigningOperation::Activating(_)))>
                                <a href="" rel="external" class="text-sm underline">
                                    {label("signing.refresh", "Refresh status")}
                                </a>
                            </Show>
                        </div>
                        {match signer {
                            Some(signer) => {
                                let signing_label = format!("{} · {} · {}", signer.algorithm, signer.kid, generation);
                                view! {
                                    <p class="text-sm">{label("signing.active", "Active signer / generation")}: <code>{signing_label}</code></p>
                                    {if has_keys {
                                        view! {
                                            <Show when=move || !interactive.get()>
                                                <p class="text-sm text-muted-foreground">{label("signing.interactiveRequired", "Key checks and activation require the interactive admin runtime.")}</p>
                                            </Show>
                                            <label class="block text-sm">
                                                {label("signing.candidate", "Verification key to check")}
                                                <Select size=Size::Sm class="mt-1 block w-full"
                                                    options=Signal::derive(move || choices.clone())
                                                    value=selected.read_only()
                                                    disabled=Signal::derive(move || !interactive.get() || operation.with(SigningOperation::blocks_selection))
                                                    on_change=Callback::new(move |kid| {
                                                        if interactive.try_get_untracked() != Some(true)
                                                            || scope_current.try_get_untracked() != Some(true)
                                                            || operation.try_get_untracked().is_none_or(|state| state.blocks_selection())
                                                        {
                                                            return;
                                                        }
                                                        // Even A -> B -> A cannot reuse A's old proof.
                                                        operation.set(SigningOperation::Idle);
                                                        selected.set(kid);
                                                    })
                                                />
                                            </label>
                                            <Button
                                                disabled=Signal::derive(move || !interactive.get() || selected.with(String::is_empty) || !operation.with(SigningOperation::can_check))
                                                on_click=check
                                            >
                                                {label("signing.check", "Check key")}
                                            </Button>
                                            {move || match operation.get() {
                                                SigningOperation::Idle => ().into_any(),
                                                SigningOperation::Checking(_) => view! {
                                                    <p role="status">{label("signing.checking", "Checking key…")}</p>
                                                }.into_any(),
                                                SigningOperation::Checked(intent, Some(args), can_activate) => view! {
                                                    <p class="text-sm">{label("signing.arguments", "Arguments for the local activation command")}</p>
                                                    <code class="break-all">{args}</code>
                                                    {can_activate.then(|| view! {
                                                        <div>
                                                            <Button
                                                                disabled=Signal::derive(move || !interactive.get())
                                                                on_click=Callback::new(move |_| activate.run(intent.clone()))
                                                            >
                                                                {label("signing.activate", "Activate on local dev server")}
                                                            </Button>
                                                        </div>
                                                    })}
                                                }.into_any(),
                                                SigningOperation::Checked(..) => view! {
                                                    <p role="status">{label("signing.notReady", "The key is not ready to activate, or the check could not be confirmed.")}</p>
                                                }.into_any(),
                                                SigningOperation::Activating(_) => view! {
                                                    <p role="status">{label("signing.activating", "Waiting for the server to confirm…")}</p>
                                                }.into_any(),
                                                SigningOperation::Settled(outcome) => view! {
                                                    <p role="status">{match outcome.as_str() {
                                                        "locally_active" => label("signing.activated", "The server confirmed activation. Refresh to see the new active signer."),
                                                        "not_started" => label("signing.notStarted", "The activation did not start. Refresh and check the key again."),
                                                        _ => label("signing.unknown", "Activation was not confirmed. Refresh status before trying again."),
                                                    }}</p>
                                                }.into_any(),
                                            }}
                                        }.into_any()
                                    } else {
                                        view! { <p class="text-sm">{label("signing.noKeys", "No verification-only keys are available.")}</p> }.into_any()
                                    }}
                                }.into_any()
                            }
                            None => view! { <p role="status">{label("signing.unavailable", "This server has no confirmed active signer.")}</p> }.into_any(),
                        }}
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

#[cfg(test)]
mod tests {
    use super::*;

    fn intent(attempt: u64) -> ReviewIntent {
        ReviewIntent {
            attempt,
            selection: AccessSigningSelection {
                generation: "8".into(),
                kid: "next".into(),
            },
        }
    }

    #[test]
    fn repeated_selection_never_reuses_an_earlier_review() {
        let current = SigningOperation::Checking(intent(2));
        assert!(current.accepts_review(&intent(2)));
        assert!(!current.accepts_review(&intent(1)));
        assert!(!SigningOperation::Idle.accepts_review(&intent(1)));
        assert!(!current.can_check());
    }

    #[test]
    fn activation_and_every_settlement_require_a_fresh_observation() {
        let running = SigningOperation::Activating(intent(1));
        assert!(running.blocks_selection());
        assert!(!running.can_check());
        for outcome in ["locally_active", "not_started", "unconfirmed"] {
            let settled = SigningOperation::Settled(outcome.into());
            assert!(settled.blocks_selection());
            assert!(!settled.can_check());
            assert!(!settled.accepts_review(&intent(1)));
        }
    }
}
