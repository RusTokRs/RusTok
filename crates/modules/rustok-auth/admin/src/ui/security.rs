use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::model::ClientAuthScope;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_forms_leptos::{FormContext, FormField, FormInput, FormLabel};
use rustok_ui_core::UiRouteContext;
use rustok_ui_forms::FormState;

use crate::core::{ChangePasswordInputError, prepare_change_password_request};
use crate::i18n::{auth_transport_error_message, session_instant_utc, t};
use crate::model::{AuthSessionItem, SessionRevocation};
use crate::transport::change_password;
use crate::ui::components::{Button, PageHeader};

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

enum SessionAction {
    One(String),
    Others,
}

impl SessionAction {
    fn available(&self, sessions: &[AuthSessionItem]) -> bool {
        sessions.iter().any(|session| {
            !session.current
                && match self {
                    Self::One(id) => session.id == *id,
                    Self::Others => true,
                }
        })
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
    let auth = use_auth();
    let scope = Signal::derive(move || auth.client_scope());
    view! {
        <For
            each=move || {
                let active = scope.get();
                active.is_ready().then_some(active).into_iter()
            }
            key=|active| active.generation
            children=move |active| view! { <ScopedSecurity active /> }
        />
    }
}

#[component]
fn ScopedSecurity(active: ClientAuthScope) -> impl IntoView {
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
    let (page_after, set_page_after) = signal(None::<(u64, String)>);
    let security_busy = Signal::derive({
        let auth = auth.clone();
        move || {
            session_action_busy.get()
                || auth_loading.get()
                || auth.client_scope() != active
                || !auth.is_authenticated()
        }
    });
    provide_context(FormContext::new(Signal::derive(move || form_state.get())));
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
                    set_page_after.set(None);
                    set_refresh_trigger.update(|generation| *generation += 1);
                }
                Err(err_str) => {
                    let message = locale_stored.with_value(|locale| {
                        auth_transport_error_message(locale.as_deref(), &err_str)
                    });
                    set_form_state.set(FormState::with_form_error(message));
                    set_success_message.set(None);
                    // A failed response does not prove the password write did not commit.
                    // Re-read the sessions without replaying the credential mutation.
                    set_page_after.set(None);
                    set_refresh_trigger.update(|generation| *generation += 1);
                }
            }
            let _ = set_session_action_busy.try_update(|busy| *busy = false);
        });
    });
    // Resolved by the request: the page mounts inside the `Async` admin layout, so a
    // `LocalResource` here leaves the reader with the `Suspense` fallback.
    let list_key = Signal::derive({
        let auth = auth.clone();
        move || {
            let generation = auth.client_scope().generation;
            let after = page_after
                .get()
                .filter(|(scope, _)| *scope == generation)
                .map(|(_, id)| id);
            (generation, refresh_trigger.get(), after)
        }
    });
    let sessions = Resource::new(
        move || (token.get(), tenant.get(), list_key.get()),
        move |(tok, ten, key)| async move {
            let result = match (tok, ten) {
                (Some(token), Some(tenant)) => {
                    crate::transport::list_sessions(token, tenant, key.2.clone())
                        .await
                        .map_err(|_| ())
                }
                _ => Err(()),
            };
            (key, result)
        },
    );
    let displayed_sessions = Signal::derive(move || {
        let expected = list_key.get();
        sessions
            .get()
            .filter(|(key, _)| *key == expected)
            .map(|(_, result)| result)
    });
    let revocation_disabled = Signal::derive(move || {
        security_busy.get()
            || !displayed_sessions.get().is_some_and(|result| {
                result.is_ok_and(|snapshot| SessionAction::Others.available(&snapshot.sessions))
            })
    });
    let on_revoke = Callback::new(move |action: SessionAction| {
        if security_busy.try_get_untracked() != Some(false)
            || !displayed_sessions
                .try_get_untracked()
                .flatten()
                .is_some_and(|result| {
                    result.is_ok_and(|snapshot| action.available(&snapshot.sessions))
                })
        {
            return;
        }
        let failure = t_local(
            "security.sessionRevocationUnconfirmed",
            "Session revocation could not be confirmed. Check the current list before trying again.",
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
        let (revoked, already_ended) = match &action {
            SessionAction::One(_) => (
                t_local("security.sessionRevoked", "Session ended."),
                t_local("security.sessionAlreadyEnded", "Session had already ended."),
            ),
            SessionAction::Others => (
                t_local(
                    "security.otherSessionsRevoked",
                    "Other sessions signed out.",
                ),
                t_local(
                    "security.otherSessionsAlreadyEnded",
                    "No other active sessions remained.",
                ),
            ),
        };
        spawn_local(async move {
            if session_action_busy.try_get_untracked().is_none() {
                return;
            }
            if !fence.is_current(&auth) {
                let _ = set_session_action_busy.try_update(|busy| *busy = false);
                return;
            }
            let result = match action {
                SessionAction::One(session_id) => {
                    crate::transport::revoke_session(
                        Some(fence.token.clone()),
                        Some(fence.tenant.clone()),
                        session_id,
                    )
                    .await
                }
                SessionAction::Others => crate::transport::revoke_other_sessions(
                    Some(fence.token.clone()),
                    Some(fence.tenant.clone()),
                )
                .await
                .map(|count| {
                    if count == 0 {
                        SessionRevocation::AlreadyEnded
                    } else {
                        SessionRevocation::Revoked
                    }
                }),
            };
            if session_action_busy.try_get_untracked().is_none() {
                return;
            }
            if fence.is_current(&auth) {
                match result {
                    Ok(outcome) => {
                        let notice = match outcome {
                            SessionRevocation::Revoked => revoked,
                            SessionRevocation::AlreadyEnded => already_ended,
                        };
                        set_session_action_notice.set(Some(notice));
                    }
                    Err(_) => set_session_action_error.set(Some(failure)),
                }
                // Read-only, including on an uncertain outcome. Do not retry the
                // write or show the previous list as if it were still confirmed.
                set_page_after.set(None);
                set_refresh_trigger.update(|generation| *generation += 1);
            }
            let _ = set_session_action_busy.try_update(|busy| *busy = false);
        });
    });

    view! {
        <section class="flex flex-1 flex-col p-4 md:px-6">
            <PageHeader
                title=t_local("security.title", "Security & sessions")
                subtitle=t_local("security.subtitle", "Monitor active sessions and keep credentials secure.")
                eyebrow=t_local("security.badge", "Security")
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
                        <FormField name="current_password" id="security-current-password">
                            <FormLabel>{t_local("security.currentPasswordLabel", "Current password")}</FormLabel>
                            <FormInput value=current_password on_input=move |value: String| set_current_password.set(value)
                                placeholder="••••••••" input_type="password" autocomplete="current-password"
                                disabled=security_busy />
                        </FormField>
                        <FormField name="new_password" id="security-new-password">
                            <FormLabel>{t_local("security.newPasswordLabel", "New password")}</FormLabel>
                            <FormInput value=new_password on_input=move |value: String| set_new_password.set(value)
                                placeholder="••••••••" input_type="password" autocomplete="new-password"
                                disabled=security_busy />
                        </FormField>
                        <p class="text-sm text-muted-foreground">
                            {t_local("security.passwordHint", "Use 12+ characters with mixed case and symbols.")}
                        </p>
                        <Button on_click=on_change_password disabled=security_busy class="w-full">
                            {t_local("security.passwordSubmit", "Update password")}
                        </Button>
                    </fieldset>
                    <Show when=move || form_state.get().form_error.is_some()>
                        <div role="alert" class="rounded-md bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                            {move || form_state.get().form_error.unwrap_or_default()}
                        </div>
                    </Show>
                    <Show when=move || success_message.get().is_some()>
                        <div role="status" class="rounded-md bg-emerald-100 border border-emerald-200 px-4 py-2 text-sm text-emerald-700 dark:bg-emerald-900/30 dark:text-emerald-400">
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
                                {t_local("security.sessionsSubtitle", "Review sessions currently authorized for this account.")}
                            </p>
                        </div>
                        <div class="flex flex-wrap items-center justify-end gap-2">
                            <button
                                type="button"
                                on:click=move |_| {
                                    set_session_action_error.set(None);
                                    set_session_action_notice.set(None);
                                    set_page_after.set(None);
                                    set_refresh_trigger.update(|n| *n += 1);
                                }
                                disabled=move || security_busy.get()
                                class="text-xs px-2.5 py-1 rounded border border-border bg-background hover:bg-muted text-foreground transition-colors cursor-pointer"
                            >
                                {t_local("security.sessionsRefresh", "Refresh")}
                            </button>
                            <Button
                                on_click=Callback::new(move |_| on_revoke.run(SessionAction::Others))
                                disabled=revocation_disabled
                                class="border border-border bg-transparent text-foreground hover:bg-accent hover:text-accent-foreground"
                            >
                                {t_local("security.signOutOtherSessions", "Sign out other sessions")}
                            </Button>
                        </div>
                    </div>

                    <Suspense fallback=move || view! { <div class="h-24 animate-pulse rounded-lg bg-muted" /> }>
                        {move || {
                            match displayed_sessions.get() {
                                None => view! {
                                    <p role="status" class="text-sm text-muted-foreground">
                                        {t_local("security.sessionsLoading", "Loading active sessions…")}
                                    </p>
                                }.into_any(),
                                Some(Ok(snapshot)) => view! {
                                    <div class="divide-y divide-border/40 overflow-hidden rounded-lg border border-border">
                                        {snapshot.sessions.into_iter().map(|s| {
                                            let s_id = s.id.clone();
                                            let is_curr = s.current;
                                            let ua = s.user_agent.filter(|value| !value.trim().is_empty());
                                            let missing = t_local("security.sessionNotRecorded", "Not recorded");
                                            let ip = s.ip_address.filter(|value| !value.trim().is_empty()).unwrap_or_else(|| missing.clone());
                                            let (created, refreshed, expires) = locale_stored.with_value(|locale| {
                                                let locale = locale.as_deref();
                                                (
                                                    session_instant_utc(locale, Some(&s.created_at)),
                                                    session_instant_utc(locale, s.last_used_at.as_deref()),
                                                    session_instant_utc(locale, Some(&s.expires_at)),
                                                )
                                            });
                                            view! {
                                                <div class="flex items-center justify-between p-3 bg-background hover:bg-muted/30 transition-colors">
                                                    <div class="space-y-1 min-w-0 pr-3">
                                                        <div class="flex items-center gap-2">
                                                            <span class="text-xs font-semibold text-foreground">{t_local("security.sessionLabel", "Session")}</span>
                                                            {if is_curr {
                                                                view! {
                                                                    <span class="rounded-full bg-emerald-100 text-emerald-800 dark:bg-emerald-950/60 dark:text-emerald-300 px-2 py-0.5 text-[10px] font-medium">
                                                                        {t_local("security.sessionCurrent", "Current session")}
                                                                    </span>
                                                                }.into_any()
                                                            } else {
                                                                ().into_any()
                                                            }}
                                                        </div>
                                                        <dl class="flex flex-wrap gap-x-3 gap-y-1 text-[11px] text-muted-foreground">
                                                            <div><dt class="inline">{t_local("security.sessionIp", "IP")}{": "}</dt><dd class="inline">{ip}</dd></div>
                                                            <div><dt class="inline">{t_local("security.sessionCreatedUtc", "Signed in (UTC)")}{": "}</dt><dd class="inline">{created}</dd></div>
                                                            <div><dt class="inline">{t_local("security.sessionRefreshedUtc", "Last refresh (UTC)")}{": "}</dt><dd class="inline">{refreshed}</dd></div>
                                                            <div><dt class="inline">{t_local("security.sessionExpiresUtc", "Expires (UTC)")}{": "}</dt><dd class="inline">{expires}</dd></div>
                                                        </dl>
                                                        <details class="text-[11px] text-muted-foreground">
                                                            <summary class="cursor-pointer">{t_local("security.sessionReportedClient", "Reported client")}</summary>
                                                            <p class="break-all">{ua.unwrap_or(missing)}</p>
                                                        </details>
                                                    </div>
                                                    <div>
                                                        {if !is_curr {
                                                            let id_clone = s_id.clone();
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="text-xs text-destructive hover:underline cursor-pointer font-medium px-2 py-1"
                                                                    on:click=move |_| on_revoke.run(SessionAction::One(id_clone.clone()))
                                                                    disabled=move || security_busy.get()
                                                                >
                                                                    {t_local("security.sessionRevoke", "Sign out session")}
                                                                </button>
                                                            }.into_any()
                                                        } else {
                                                            ().into_any()
                                                        }}
                                                    </div>
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                    <div class="flex flex-wrap justify-end gap-2">
                                        <Show when=move || list_key.get().2.is_some()>
                                            <Button
                                                on_click=Callback::new(move |_| {
                                                    if !security_busy.get_untracked() {
                                                        set_page_after.set(None);
                                                        set_refresh_trigger.update(|n| *n += 1);
                                                    }
                                                })
                                                disabled=security_busy
                                            >{t_local("security.sessionsFirst", "First page")}</Button>
                                        </Show>
                                        {snapshot.next_after.map(|after| view! {
                                            <Button
                                                on_click=Callback::new(move |_| {
                                                    if security_busy.get_untracked() {
                                                        return;
                                                    }
                                                    let key = list_key.get_untracked();
                                                    let still_displayed = displayed_sessions.get_untracked().is_some_and(|result| {
                                                        result.is_ok_and(|page| page.next_after.as_deref() == Some(after.as_str()))
                                                    });
                                                    if still_displayed {
                                                        set_page_after.set(Some((key.0, after.clone())));
                                                    }
                                                })
                                                disabled=security_busy
                                            >{t_local("security.sessionsNext", "Next page")}</Button>
                                        })}
                                    </div>
                                }.into_any(),
                                Some(Err(_)) => view! {
                                    <div role="alert" class="rounded-lg bg-destructive/10 border border-destructive/20 p-4 text-xs text-destructive">
                                        {t_local("security.sessionsLoadFailed", "Could not verify the active session list. Refresh to try again.")}
                                    </div>
                                }.into_any(),
                            }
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
    fn only_observed_non_current_sessions_enable_revocation() {
        let session = |id: &str, current| AuthSessionItem {
            id: id.to_string(),
            ip_address: None,
            user_agent: None,
            last_used_at: None,
            expires_at: String::new(),
            created_at: String::new(),
            current,
        };
        let current = session("current", true);
        let other = session("other", false);
        assert!(!SessionAction::Others.available(&[]));
        assert!(!SessionAction::Others.available(std::slice::from_ref(&current)));
        let items = [current, other];
        assert!(!SessionAction::One("current".into()).available(&items));
        assert!(!SessionAction::One("absent".into()).available(&items));
        assert!(SessionAction::One("other".into()).available(&items));
        assert!(SessionAction::Others.available(&items));
    }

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
