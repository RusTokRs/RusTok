use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_forms::FormState;

use crate::core::{ChangePasswordInputError, prepare_change_password_request};
use crate::i18n::{auth_transport_error_message, t};
use crate::model::SessionRevocation;
use crate::transport::change_password;
use crate::ui::components::{Button, Input, PageHeader};

/// Keep security operations bound to the displayed authentication scope.
struct SecurityActionFence {
    scope: rustok_auth_ui::model::ClientAuthScope,
    token: String,
    tenant: String,
}

impl SecurityActionFence {
    fn capture(auth: &rustok_auth_ui::ui::leptos::AuthContext) -> Option<Self> {
        let session = auth.session().try_get_untracked().flatten()?;
        let fence = Self {
            scope: auth.client_scope_untracked(),
            token: session.token,
            tenant: session.tenant,
        };
        fence.is_current(auth).then_some(fence)
    }

    fn is_current(&self, auth: &rustok_auth_ui::ui::leptos::AuthContext) -> bool {
        self.scope.is_ready()
            && auth.client_scope_untracked() == self.scope
            && untrack(|| auth.is_authenticated())
            && auth
                .session()
                .try_get_untracked()
                .flatten()
                .is_some_and(|session| session.token == self.token && session.tenant == self.tenant)
            && rustok_auth_ui::ui::leptos::storage::get_token().as_deref()
                == Some(self.token.as_str())
            && rustok_auth_ui::ui::leptos::storage::matches_request_tenant(&self.tenant)
    }
}

fn begin_security_action(busy: WriteSignal<bool>) -> bool {
    busy.try_update(|busy| {
        if *busy {
            false
        } else {
            *busy = true;
            true
        }
    }) == Some(true)
}

#[component]
pub fn Security() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale_stored = StoredValue::new(route_context.locale);
    let t_local = move |key: &str, fallback: &str| {
        locale_stored.with_value(|l| t(l.as_deref(), key, fallback))
    };

    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();

    let (current_password, set_current_password) = signal(String::new());
    let (new_password, set_new_password) = signal(String::new());
    let (form_state, set_form_state) = signal(FormState::idle());
    let (success_message, set_success_message) = signal(Option::<String>::None);
    let (session_action_error, set_session_action_error) = signal(Option::<String>::None);
    let (session_action_notice, set_session_action_notice) = signal(Option::<String>::None);
    let (session_action_busy, set_session_action_busy) = signal(false);
    let auth_loading = auth.is_loading();

    let (refresh_trigger, set_refresh_trigger) = signal(0usize);
    let security_busy = Signal::derive(move || session_action_busy.get() || auth_loading.get());
    let password_auth = auth.clone();
    let on_change_password = Callback::new(move |_| {
        if security_busy.try_get_untracked() != Some(false) {
            return;
        }
        set_success_message.set(None);
        let Some(fence) = SecurityActionFence::capture(&password_auth) else {
            set_form_state.set(FormState::with_form_error(t_local(
                "errors.auth.unauthorized",
                "You are not authorized to perform this action.",
            )));
            return;
        };
        let request = match prepare_change_password_request(
            Some(fence.token.clone()),
            Some(fence.tenant.clone()),
            current_password.get_untracked(),
            new_password.get_untracked(),
        ) {
            Ok(request) => request,
            Err(ChangePasswordInputError::MissingPasswords) => {
                set_form_state.set(FormState::with_form_error(t_local(
                    "security.passwordRequired",
                    "Enter current and new passwords.",
                )));
                return;
            }
            Err(ChangePasswordInputError::Unauthorized) => {
                set_form_state.set(FormState::with_form_error(t_local(
                    "errors.auth.unauthorized",
                    "You are not authorized to perform this action.",
                )));
                return;
            }
            Err(ChangePasswordInputError::MissingTenant) => {
                set_form_state.set(FormState::with_form_error(t_local(
                    "errors.auth.missingTenant",
                    "Tenant context is required.",
                )));
                return;
            }
        };

        if !begin_security_action(set_session_action_busy) {
            return;
        }
        set_form_state.set(FormState::submitting());
        let auth = password_auth.clone();

        spawn_local(async move {
            if session_action_busy.try_get_untracked().is_none() {
                return;
            }
            if !fence.is_current(&auth) {
                let _ = set_form_state.try_update(|state| *state = FormState::idle());
                let _ = set_session_action_busy.try_update(|busy| *busy = false);
                return;
            }

            let result = change_password(
                request.token,
                request.tenant,
                request.current_password,
                request.new_password,
            )
            .await;

            if session_action_busy.try_get_untracked().is_none() {
                return;
            }
            if !fence.is_current(&auth) {
                let _ = set_form_state.try_update(|state| *state = FormState::idle());
                let _ = set_session_action_busy.try_update(|busy| *busy = false);
                return;
            }
            match result {
                Ok(()) => {
                    set_form_state.set(FormState::idle());
                    set_success_message.set(Some(t_local(
                        "security.passwordUpdated",
                        "Password updated. Other active sessions were signed out.",
                    )));
                    set_current_password.set(String::new());
                    set_new_password.set(String::new());
                    set_refresh_trigger.update(|generation| *generation += 1);
                }
                Err(err_str) => {
                    let message = locale_stored.with_value(|locale| {
                        auth_transport_error_message(locale.as_deref(), &err_str)
                    });
                    set_form_state.set(FormState::with_form_error(message));
                    set_success_message.set(None);
                }
            }
            let _ = set_session_action_busy.try_update(|busy| *busy = false);
        });
    });
    // Resolved by the request: the page mounts inside the `Async` admin layout, so a
    // `LocalResource` here leaves the reader with the `Suspense` fallback.
    let sessions = Resource::new(
        move || (token.get(), tenant.get(), refresh_trigger.get()),
        move |(tok, ten, _generation)| async move {
            crate::transport::list_sessions(tok, ten, Some(50)).await
        },
    );

    let single_session_auth = auth.clone();
    let on_revoke_session = Callback::new(move |session_id: String| {
        if auth_loading.try_get_untracked().unwrap_or(true)
            || session_action_busy.try_get_untracked().unwrap_or(true)
        {
            return;
        }
        let failure = t_local(
            "security.sessionRevocationUnconfirmed",
            "Session revocation could not be confirmed. Refresh the list or retry.",
        );
        let Some(fence) = SecurityActionFence::capture(&single_session_auth) else {
            set_session_action_notice.set(None);
            set_session_action_error.set(Some(failure));
            return;
        };
        if !begin_security_action(set_session_action_busy) {
            return;
        }
        set_session_action_error.set(None);
        set_session_action_notice.set(None);
        let auth = single_session_auth.clone();
        let revoked = t_local("security.sessionRevoked", "Session ended.");
        let already_ended = t_local("security.sessionAlreadyEnded", "Session had already ended.");
        spawn_local(async move {
            let result = if fence.is_current(&auth) {
                crate::transport::revoke_session(
                    Some(fence.token.clone()),
                    Some(fence.tenant.clone()),
                    session_id,
                )
                .await
                .map(Some)
            } else {
                Ok(None)
            };
            if set_session_action_busy
                .try_update(|busy| *busy = false)
                .is_none()
                || !fence.is_current(&auth)
            {
                return;
            }
            match result {
                Ok(Some(outcome)) => {
                    let notice = match outcome {
                        SessionRevocation::Revoked => revoked,
                        SessionRevocation::AlreadyEnded => already_ended,
                    };
                    set_session_action_notice.set(Some(notice));
                    set_refresh_trigger.update(|n| *n += 1);
                }
                Err(_) => set_session_action_error.set(Some(failure)),
                Ok(None) => {}
            }
        });
    });

    let on_sign_out_all = Callback::new(move |_| {
        if auth.is_loading().try_get_untracked().unwrap_or(true)
            || session_action_busy.try_get_untracked().unwrap_or(true)
        {
            return;
        }
        let failure = t_local(
            "security.signOutAllFailed",
            "Sign-out could not be confirmed. Check active sessions or retry from the account menu.",
        );
        let Some(fence) = SecurityActionFence::capture(&auth) else {
            set_session_action_notice.set(None);
            set_session_action_error.set(Some(failure));
            return;
        };
        if !begin_security_action(set_session_action_busy) {
            return;
        }
        set_session_action_error.set(None);
        set_session_action_notice.set(None);
        let auth = auth.clone();
        spawn_local(async move {
            // The scheduled task can start after a route or auth transition.
            let confirmed = if fence.is_current(&auth) {
                crate::transport::revoke_all_sessions(
                    Some(fence.token.clone()),
                    Some(fence.tenant.clone()),
                )
                .await
                .is_ok()
            } else {
                false
            };
            let signed_out = if confirmed && fence.is_current(&auth) {
                auth.sign_out().await.is_ok()
            } else {
                false
            };
            if !signed_out {
                set_session_action_error.set(Some(failure));
            }
            set_session_action_busy.set(false);
        });
    });

    view! {
        <section class="flex flex-1 flex-col p-4 md:px-6">
            <PageHeader
                title=t_local("security.title", "Security & sessions")
                subtitle=t_local("security.subtitle", "Monitor active sessions and keep credentials secure.")
                eyebrow=t_local("security.badge", "Security")
                actions=view! {
                    <Button
                        on_click=on_sign_out_all
                        disabled=Signal::derive(move || session_action_busy.get() || auth_loading.get())
                        class="border border-border bg-transparent text-foreground hover:bg-accent hover:text-accent-foreground"
                    >
                        {t_local("security.signOutAll", "Sign out all sessions")}
                    </Button>
                }
                .into_any()
            />
            <Show when=move || session_action_error.get().is_some()>
                <p role="alert" class="mb-4 rounded-md border border-destructive/20 bg-destructive/10 px-4 py-2 text-sm text-destructive">
                    {move || session_action_error.get().unwrap_or_default()}
                </p>
            </Show>
            <Show when=move || session_action_notice.get().is_some()>
                <p role="status" class="mb-4 rounded-md border border-border bg-muted px-4 py-2 text-sm text-foreground">
                    {move || session_action_notice.get().unwrap_or_default()}
                </p>
            </Show>

            <div class="grid gap-6 lg:grid-cols-2">
                <div class="grid gap-4 rounded-xl border border-border bg-card p-6 shadow-sm">
                    <h3 class="text-lg font-semibold text-card-foreground">
                        {t_local("security.passwordTitle", "Change password")}
                    </h3>
                    <p class="text-sm text-muted-foreground">
                        {t_local("security.passwordSubtitle", "Use a strong password unique to this admin account.")}
                    </p>
                    <fieldset disabled=move || security_busy.get() class="grid gap-4">
                        <Input
                            value=current_password
                            set_value=set_current_password
                            placeholder="••••••••"
                            type_="password"
                            label=t_local("security.currentPasswordLabel", "Current password")
                        />
                        <Input
                            value=new_password
                            set_value=set_new_password
                            placeholder="••••••••"
                            type_="password"
                            label=t_local("security.newPasswordLabel", "New password")
                        />
                        <p class="text-sm text-muted-foreground">
                            {t_local("security.passwordHint", "Use 12+ characters with mixed case and symbols.")}
                        </p>
                        <Button on_click=on_change_password disabled=security_busy class="w-full">
                            {t_local("security.passwordSubmit", "Update password")}
                        </Button>
                    </fieldset>
                    <Show when=move || form_state.get().form_error.is_some()>
                        <div class="rounded-md bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                            {move || form_state.get().form_error.unwrap_or_default()}
                        </div>
                    </Show>
                    <Show when=move || success_message.get().is_some()>
                        <div class="rounded-md bg-emerald-100 border border-emerald-200 px-4 py-2 text-sm text-emerald-700 dark:bg-emerald-900/30 dark:text-emerald-400">
                            {move || success_message.get().unwrap_or_default()}
                        </div>
                    </Show>
                </div>

                <div class="grid gap-4 rounded-xl border border-border bg-card p-6 shadow-sm">
                    <div class="flex items-center justify-between">
                        <div>
                            <h3 class="text-lg font-semibold text-card-foreground">
                                {t_local("security.sessionsTitle", "Active sessions")}
                            </h3>
                            <p class="text-sm text-muted-foreground">
                                {t_local("security.sessionsSubtitle", "Review devices that are currently signed in.")}
                            </p>
                        </div>
                        <button
                            type="button"
                            on:click=move |_| {
                                set_session_action_error.set(None);
                                set_session_action_notice.set(None);
                                set_refresh_trigger.update(|n| *n += 1);
                            }
                            disabled=move || session_action_busy.get()
                            class="text-xs px-2.5 py-1 rounded border border-border bg-background hover:bg-muted text-foreground transition-colors cursor-pointer"
                        >
                            "Refresh"
                        </button>
                    </div>

                    <Suspense fallback=move || view! { <div class="h-24 animate-pulse rounded-lg bg-muted" /> }>
                        {let view_sessions = sessions;
                        move || {
                            view_sessions.get().map(|res| match res {
                                Ok(items) if items.is_empty() => view! {
                                    <div class="rounded-lg bg-muted px-4 py-8 text-center text-sm text-muted-foreground">
                                        "No active sessions found."
                                    </div>
                                }.into_any(),
                                Ok(items) => view! {
                                    <div class="divide-y divide-border/40 overflow-hidden rounded-lg border border-border">
                                        {items.into_iter().map(|s| {
                                            let s_id = s.id.clone();
                                            let is_curr = s.current;
                                            let ua = s.user_agent.unwrap_or_else(|| "Unknown device / agent".to_string());
                                            let ip = s.ip_address.unwrap_or_else(|| "Unknown IP".to_string());
                                            let on_revoke = on_revoke_session;
                                            view! {
                                                <div class="flex items-center justify-between p-3 bg-background hover:bg-muted/30 transition-colors">
                                                    <div class="space-y-1 min-w-0 pr-3">
                                                        <div class="flex items-center gap-2">
                                                            <span class="text-xs font-semibold truncate text-foreground">{ua}</span>
                                                            {if is_curr {
                                                                view! {
                                                                    <span class="rounded-full bg-emerald-100 text-emerald-800 dark:bg-emerald-950/60 dark:text-emerald-300 px-2 py-0.5 text-[10px] font-medium">
                                                                        "Current"
                                                                    </span>
                                                                }.into_any()
                                                            } else {
                                                                ().into_any()
                                                            }}
                                                        </div>
                                                        <div class="flex items-center gap-2 text-[11px] text-muted-foreground font-mono">
                                                            <span>{ip}</span>
                                                            <span>"•"</span>
                                                            <span>{s.created_at}</span>
                                                        </div>
                                                    </div>
                                                    <div>
                                                        {if !is_curr {
                                                            let id_clone = s_id.clone();
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="text-xs text-destructive hover:underline cursor-pointer font-medium px-2 py-1"
                                                                    on:click=move |_| on_revoke.run(id_clone.clone())
                                                                    disabled=move || session_action_busy.get() || auth_loading.get()
                                                                >
                                                                    "Revoke"
                                                                </button>
                                                            }.into_any()
                                                        } else {
                                                            view! {
                                                                <span class="text-xs text-muted-foreground italic px-2">"Active"</span>
                                                            }.into_any()
                                                        }}
                                                    </div>
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any(),
                                Err(err) => view! {
                                    <div class="rounded-lg bg-destructive/10 border border-destructive/20 p-4 text-xs text-destructive">
                                        {format!("Failed to load sessions: {err}")}
                                    </div>
                                }.into_any(),
                            })
                        }}
                    </Suspense>
                </div>
            </div>
        </section>
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod security_action_tests {
    use super::*;

    #[test]
    fn security_actions_share_one_disposable_in_flight_gate() {
        let owner = Owner::new();
        let busy = owner.with(|| signal(false).1);
        assert!(begin_security_action(busy));
        assert!(!begin_security_action(busy));
        busy.set(false);
        assert!(begin_security_action(busy));
        owner.cleanup();
        assert!(!begin_security_action(busy));
    }

    fn auth_user(verification_required: bool) -> rustok_auth_ui::model::AuthUser {
        rustok_auth_ui::model::AuthUser {
            id: "operator".to_string(),
            email: "operator@example.test".to_string(),
            name: None,
            role: "admin".to_string(),
            email_verification_required: verification_required,
            permissions: Vec::new(),
        }
    }

    #[test]
    fn security_fence_requires_a_live_verified_owner_and_session() {
        let owner = Owner::new();
        let (auth, fence) = owner.with(|| {
            rustok_auth_ui::ui::leptos::provide_server_auth_snapshot(
                rustok_auth_ui::ui::leptos::ServerAuthSnapshot {
                    session: Some(rustok_auth_ui::model::AuthSession {
                        token: "test-access".to_string(),
                        tenant: "shop".to_string(),
                        expires_at: i64::MAX,
                    }),
                    user: Some(auth_user(false)),
                },
            );
            let auth = rustok_auth_ui::ui::leptos::AuthContext::new();
            let fence = SecurityActionFence::capture(&auth).unwrap();
            assert!(fence.is_current(&auth));
            (auth, fence)
        });
        owner.cleanup();
        assert!(!fence.is_current(&auth));
        assert!(SecurityActionFence::capture(&auth).is_none());

        for (expiry, user) in [
            (0, Some(auth_user(false))),
            (i64::MAX, Some(auth_user(true))),
            (i64::MAX, None),
        ] {
            Owner::new().with(|| {
                rustok_auth_ui::ui::leptos::provide_server_auth_snapshot(
                    rustok_auth_ui::ui::leptos::ServerAuthSnapshot {
                        session: Some(rustok_auth_ui::model::AuthSession {
                            token: "test-access".to_string(),
                            tenant: "shop".to_string(),
                            expires_at: expiry,
                        }),
                        user,
                    },
                );
                let auth = rustok_auth_ui::ui::leptos::AuthContext::new();
                assert!(SecurityActionFence::capture(&auth).is_none());
            });
        }
    }
}
