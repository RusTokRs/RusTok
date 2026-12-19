use leptos::prelude::*;
use leptos::task::spawn_local_scoped_with_cancellation;
use rustok_auth_ui::ui::leptos::AuthContext;
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, Size};

use crate::i18n::t;
use crate::model::{ReactionAction, ReactionSnapshotView, ReactionSubjectUiRef};
use crate::transport;

// The key includes the canonical generation, not just credential values:
// A -> B -> A must retire the original callbacks even if values repeat.
#[derive(Clone, Eq, PartialEq, Hash)]
struct ReactionBinding {
    generation: u64,
    context: transport::ReactionStorefrontTransportContext,
    actor: Option<String>,
}

fn reaction_binding(auth: Option<&AuthContext>) -> Option<ReactionBinding> {
    let Some(auth) = auth else {
        // A detached server render may show public aggregates, but a browser
        // without its canonical Auth owner must not infer a guest identity.
        return (!cfg!(target_arch = "wasm32")).then(|| ReactionBinding {
            generation: 0,
            context: transport::ReactionStorefrontTransportContext::from_auth(None),
            actor: None,
        });
    };
    let scope = auth.client_scope();
    if !scope.is_ready() || auth.is_loading().try_get()? {
        return None;
    }
    let session = auth.session().try_get()?;
    let user = auth.user().try_get()?;
    let mut context = transport::ReactionStorefrontTransportContext::from_auth(Some(auth));
    // Never downgrade an expired, restricted or partially observed pair
    // to guest just because its usable bearer is absent.
    let actor = match (session, user) {
        (Some(session), Some(user))
            if context.access_token.as_ref() == Some(&session.token)
                && context.tenant_slug.as_ref() == Some(&session.tenant) =>
        {
            Some(user.id)
        }
        (None, None) if context.access_token.is_none() => {
            context.tenant_slug =
                rustok_auth_ui::ui::leptos::storage::get_tenant().or(context.tenant_slug);
            None
        }
        _ => return None,
    };
    if cfg!(target_arch = "wasm32")
        && context.tenant_slug.as_deref().is_none_or(|tenant| {
            !rustok_auth_ui::ui::leptos::storage::matches_request_tenant(tenant)
        })
    {
        return None;
    }
    if auth.client_scope() != scope {
        return None;
    }
    Some(ReactionBinding {
        generation: scope.generation,
        context,
        actor,
    })
}

#[component]
pub fn ReactionBar(subject: ReactionSubjectUiRef) -> impl IntoView {
    let auth = use_context::<AuthContext>();
    let auth_for_render = auth.clone();
    view! {
        <For each=move || reaction_binding(auth_for_render.as_ref()).into_iter()
            key=|binding| binding.clone()
            children=move |binding| {
                let context = binding.context.clone();
                let auth = auth.clone();
                // Read the owner again synchronously; a cached Memo is not
                // the dispatch/admission fence.
                let is_current = Callback::new(move |()| {
                    reaction_binding(auth.as_ref()).as_ref() == Some(&binding)
                });
                view! { <ReactionSession subject=subject.clone() context is_current /> }
            } />
    }
}

#[component]
fn ReactionSession(
    subject: ReactionSubjectUiRef,
    context: transport::ReactionStorefrontTransportContext,
    is_current: Callback<(), bool>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let label = t(locale.as_deref(), "reactions.label", "Reactions");
    let loading_label = t(
        locale.as_deref(),
        "reactions.loading",
        "Loading reactions\u{2026}",
    );
    let load_error_label = t(
        locale.as_deref(),
        "reactions.error.load",
        "Reactions are temporarily unavailable.",
    );
    let update_error_label = t(
        locale.as_deref(),
        "reactions.error.update",
        "Could not update this reaction.",
    );
    let sign_in_label = t(locale.as_deref(), "reactions.signIn", "Sign in to react.");
    let empty_label = t(
        locale.as_deref(),
        "reactions.empty",
        "No reactions are available for this item.",
    );
    let like_label = t(locale.as_deref(), "reactions.like", "Like");
    let selected_label = t(locale.as_deref(), "reactions.selected", "Selected");

    let authenticated = context.access_token.is_some();
    let resource_context = context.clone();
    let mutation_context = context;
    let resource_subject = subject.clone();
    let mutation_subject = subject;

    let (settled_snapshot, set_settled_snapshot) =
        signal(None::<Result<ReactionSnapshotView, String>>);
    let (mutation_busy, set_mutation_busy) = signal(false);
    let (mutation_error, set_mutation_error) = signal(false);

    let snapshot_resource = Resource::new_blocking(
        move || resource_subject.clone(),
        move |subject| {
            let context = resource_context.clone();
            async move {
                if is_current.try_run(()) != Some(true) {
                    return Err(String::new());
                }
                let mut snapshot = transport::load_reaction_snapshot(context, subject).await?;
                if is_current.try_run(()) != Some(true) {
                    return Err(String::new());
                }
                // Public reads must never expose an ambient actor projection.
                if !authenticated {
                    snapshot.actor_state = None;
                }
                Ok(snapshot)
            }
        },
    );

    let session_owner = Owner::current();
    let on_toggle = Callback::new(move |(reaction, action): (String, ReactionAction)| {
        if !authenticated
            || is_current.try_run(()) != Some(true)
            || mutation_busy.try_get_untracked() != Some(false)
        {
            return;
        }
        let context = mutation_context.clone();
        let subject = mutation_subject.clone();
        set_mutation_busy.set(true);
        set_mutation_error.set(false);
        let run_mutation = move || {
            spawn_local_scoped_with_cancellation(async move {
                let write_context = context.clone();
                let write_subject = subject.clone();
                let result = crate::core::settle_reaction_mutation(
                    || transport::apply_reaction(write_context, write_subject, reaction, action),
                    || transport::load_reaction_snapshot(context, subject),
                    || is_current.try_run(()) == Some(true),
                )
                .await;
                if is_current.try_run(()) != Some(true) {
                    return;
                }
                match result {
                    Ok(Some(settled)) => {
                        set_mutation_error.set(settled.write_failed);
                        set_settled_snapshot.set(Some(Ok(settled.snapshot)));
                    }
                    Ok(None) => return,
                    Err(_) => {
                        // A failed canonical reload removes stale interactive controls.
                        set_settled_snapshot.set(Some(Err(String::new())));
                    }
                }
                set_mutation_busy.set(false);
            });
        };
        if let Some(owner) = session_owner.as_ref() {
            owner.with(run_mutation);
        } else {
            run_mutation();
        }
    });

    view! {
        <section class="space-y-2" aria-label=label.clone()>
            <div class="flex flex-wrap items-center gap-2">
                <span class="text-xs font-semibold uppercase tracking-[0.16em] text-muted-foreground">
                    {label.clone()}
                </span>
                {move || (is_current.try_run(()) == Some(true) && mutation_error.get()).then(|| view! {
                    <span class="text-xs text-destructive" role="status" aria-live="polite">
                        {update_error_label.clone()}
                    </span>
                })}
            </div>

            <Suspense fallback=move || view! {
                <div class="inline-flex items-center rounded-full border border-border bg-muted/30 px-3 py-1.5 text-xs text-muted-foreground" role="status" aria-live="polite">
                    {loading_label.clone()}
                </div>
            }>
                {move || {
                    let load_error_label = load_error_label.clone();
                    let sign_in_label = sign_in_label.clone();
                    let empty_label = empty_label.clone();
                    let like_label = like_label.clone();
                    let selected_label = selected_label.clone();
                    let on_toggle = on_toggle;
                    Suspend::new(async move {
                        let initial = snapshot_resource.await.map_err(|_| String::new());
                        move || if is_current.try_run(()) != Some(true) {
                            ().into_any()
                        } else { match settled_snapshot.get().unwrap_or_else(|| initial.clone()) {
                            Ok(snapshot) => view! {
                                <ReactionButtons
                                    snapshot
                                    mutation_busy
                                    on_toggle
                                    sign_in_label=sign_in_label.clone()
                                    empty_label=empty_label.clone()
                                    like_label=like_label.clone()
                                    selected_label=selected_label.clone()
                                />
                            }
                            .into_any(),
                            Err(_) => view! {
                                <p class="text-xs text-muted-foreground" role="status" aria-live="polite">
                                    {load_error_label.clone()}
                                </p>
                            }
                            .into_any(),
                        }}
                    })
                }}
            </Suspense>
        </section>
    }
}

#[component]
fn ReactionButtons(
    snapshot: ReactionSnapshotView,
    mutation_busy: ReadSignal<bool>,
    on_toggle: Callback<(String, ReactionAction)>,
    sign_in_label: String,
    empty_label: String,
    like_label: String,
    selected_label: String,
) -> impl IntoView {
    if snapshot.catalog.keys.is_empty() {
        return view! {
            <p class="text-xs text-muted-foreground">{empty_label}</p>
        }
        .into_any();
    }

    let can_mutate = snapshot.can_mutate();
    let controls = snapshot
        .controls(&like_label, &selected_label)
        .into_iter()
        .map(|control| {
            let reaction_for_click = control.reaction;
            let action = control.action;
            let selected = control.selected;
            view! {
                <Button size=Size::Sm variant=ButtonVariant::Outline
                    attr:aria-pressed=selected.to_string() attr:aria-label=control.aria_label
                    attr:aria-busy=move || mutation_busy.get().to_string()
                    disabled=Signal::derive(move || !can_mutate || mutation_busy.get())
                    on_click=Box::new(move || on_toggle.run((reaction_for_click.clone(), action)))>
                    <span>{control.label}</span>
                    <span class="tabular-nums text-xs text-muted-foreground">{control.count}</span>
                </Button>
            }
        })
        .collect_view();

    view! {
        <div class="space-y-2">
            <div class="flex flex-wrap gap-2">{controls}</div>
            {(!can_mutate).then(|| view! {
                <p class="text-xs text-muted-foreground">{sign_in_label}</p>
            })}
        </div>
    }
    .into_any()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use rustok_auth_ui::{
        model::{AuthSession, AuthUser},
        ui::leptos::{ServerAuthSnapshot, provide_server_auth_snapshot},
    };

    #[test]
    fn generation_is_part_of_reaction_binding_even_for_equal_credentials() {
        let original = ReactionBinding {
            generation: 1,
            context: transport::ReactionStorefrontTransportContext::new(
                Some("access".into()),
                Some("shop".into()),
            ),
            actor: Some("actor".into()),
        };
        let mut replacement = original.clone();
        replacement.generation = 3;
        assert!(original != replacement);
    }

    #[test]
    fn restricted_or_disposed_auth_owner_cannot_load_guest_reactions() {
        let owner = Owner::new();
        let auth = owner.with(|| {
            provide_server_auth_snapshot(ServerAuthSnapshot {
                session: Some(AuthSession {
                    token: "access".into(),
                    expires_at: i64::MAX,
                    tenant: "shop".into(),
                }),
                user: Some(AuthUser {
                    id: "actor".into(),
                    email: "actor@example.test".into(),
                    name: None,
                    role: "customer".into(),
                    permissions: Vec::new(),
                    email_verification_required: true,
                }),
            });
            let auth = AuthContext::new();
            assert!(reaction_binding(Some(&auth)).is_none());
            auth
        });
        owner.cleanup();
        assert!(reaction_binding(Some(&auth)).is_none());
    }
}
