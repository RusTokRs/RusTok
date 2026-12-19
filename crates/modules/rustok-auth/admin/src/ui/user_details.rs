use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_params};
use leptos_router::params::Params;
use rustok_api::{Permission, has_effective_permission};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_forms_leptos::FormInput;
use rustok_ui_core::{AdminQueryKey, UiRouteContext, encode_ui_query_pairs};
use rustok_ui_forms::FormState;
use rustok_ui_leptos::{Select, SelectOption};

use crate::core::{
    AuthTransportErrorKind, UserEditFormValues, graphql_user_view, prepare_update_user_input,
    selected_user_role,
};
use crate::i18n::{localized_auth_transport_error, t};
use crate::model::{UserAdminScope, UserDetailsSnapshot, UserRoleChoice, matches_user_identity};
use crate::transport::{
    delete_user_details, fetch_user, fetch_user_role_choices, update_user_details,
    user_creation_scope,
};
use crate::ui::components::{Button, PageHeader};

/// Builds a resource the response resolves.
///
/// The module admin mounts inside the layout route that declares `SsrMode::Async`, so a
/// `LocalResource` here is `pending()` on the server and the reader is served the `Suspense`
/// fallback. See `DECISIONS/2026-11-13-standalone-admin-editor-delivery.md`.
fn loaded_resource<S, Fut, T>(
    source: impl Fn() -> S + Send + Sync + 'static,
    fetcher: impl Fn(S) -> Fut + Send + Sync + 'static,
) -> Resource<T>
where
    S: PartialEq + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = T> + Send + 'static,
    T: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
{
    Resource::new(source, fetcher)
}

const KEEP_CURRENT_ROLE: &str = "keep-current-role";

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("ACTIVE", "Active"),
    ("INACTIVE", "Inactive"),
    ("BANNED", "Banned"),
];

fn choice_value(value: &str, choices: &[(&str, &str)]) -> String {
    choices
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(value))
        .map_or(value, |(key, _)| *key)
        .to_string()
}

fn edit_choices(current: &str, choices: &[(&str, &str)]) -> Vec<SelectOption> {
    let mut options = choices
        .iter()
        .map(|(key, label)| SelectOption::new(*key, *label))
        .collect::<Vec<_>>();
    if !current.is_empty()
        && !choices
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case(current))
    {
        // Keep the existing custom/unlisted value selectable as "unchanged".
        options.insert(0, SelectOption::new(current, current));
    }
    options
}

#[derive(Clone, PartialEq, Eq)]
struct UserDetailsIntent {
    id: String,
    tenant: Option<String>,
    token: Option<String>,
    scope: UserAdminScope,
    generation: u64,
}

#[derive(Clone)]
struct UserEditBaseline {
    intent: UserDetailsIntent,
    form: UserEditFormValues,
    revision: u64,
}

#[derive(Clone)]
enum RoleChoicesState {
    Loading,
    Unavailable,
    Ready(Vec<UserRoleChoice>),
}

type UserDetailsRead = (
    u64,
    u64,
    String,
    Result<UserDetailsSnapshot, AuthTransportErrorKind>,
);

// Resource may retain its old value during refetch. Admission applies to
// every consumer (display, edit, delete and history), not just the write.
fn current_user_details_result(
    read: Option<UserDetailsRead>,
    ready: bool,
    generation: u64,
    revision: u64,
    requested_id: &str,
    scope: Option<&UserAdminScope>,
) -> Option<Result<UserDetailsSnapshot, AuthTransportErrorKind>> {
    let (read_generation, read_revision, read_id, result) = read?;
    if !ready
        || read_generation != generation
        || read_revision != revision
        || read_id != requested_id
    {
        return None;
    }
    Some(result.and_then(|snapshot| {
        if scope.is_none()
            || snapshot.scope.as_ref() != scope
            || snapshot
                .user
                .as_ref()
                .is_some_and(|user| !matches_user_identity(requested_id, &user.id))
        {
            Err(AuthTransportErrorKind::Unknown)
        } else {
            Ok(snapshot)
        }
    }))
}

#[derive(Params, PartialEq)]
struct UserParams {
    id: Option<String>,
}

#[component]
pub fn UserDetails(
    #[prop(optional)] role_history_route: Option<Signal<Option<String>>>,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = StoredValue::new(route_context.locale);
    let t_local =
        move |key: &str, fallback: &str| locale.with_value(|l| t(l.as_deref(), key, fallback));

    let token = use_token();
    let tenant = use_tenant();
    let auth = use_auth();
    let permission_auth = auth.clone();
    let can_read = Signal::derive(move || {
        permission_auth.client_scope().is_ready()
            && permission_auth.user().with(|user| {
                user.as_ref().is_some_and(|user| {
                    !user.email_verification_required
                        && has_effective_permission(
                            &user
                                .permissions
                                .iter()
                                .filter_map(|key| key.parse::<Permission>().ok())
                                .collect::<Vec<_>>(),
                            &Permission::USERS_READ,
                        )
                })
            })
    });
    let client_scope = Signal::derive(move || auth.client_scope());
    let navigate = use_navigate();
    let params = use_params::<UserParams>();

    let current_user_id = move || {
        params.with(|params| {
            params
                .as_ref()
                .ok()
                .and_then(|params| params.id.clone())
                .unwrap_or_default()
        })
    };
    let intent_is_current = move |intent: &UserDetailsIntent| {
        client_scope
            .try_get_untracked()
            .is_some_and(|scope| scope.is_ready() && scope.generation == intent.generation)
            && can_read.try_get_untracked() == Some(true)
            && token.try_get_untracked().as_ref() == Some(&intent.token)
            && tenant.try_get_untracked().as_ref() == Some(&intent.tenant)
            && matches_user_identity(&current_user_id(), &intent.id)
            && user_creation_scope(intent.token.as_deref(), intent.tenant.clone()).as_ref()
                == Some(&intent.scope)
    };
    let (read_revision, set_read_revision) = signal(0_u64);
    let reload_user = move || set_read_revision.update(|value| *value = value.wrapping_add(1));
    let user_resource = loaded_resource(
        move || {
            (
                current_user_id(),
                token.get(),
                tenant.get(),
                client_scope.get().generation,
                read_revision.get(),
                can_read.get(),
            )
        },
        move |(user_id, token_value, tenant_value, generation, revision, admitted)| async move {
            let result = if admitted
                && user_creation_scope(token_value.as_deref(), tenant_value.clone()).is_some()
            {
                fetch_user(user_id.clone(), token_value, tenant_value).await
            } else {
                Err(AuthTransportErrorKind::Unauthorized)
            };
            (generation, revision, user_id, result)
        },
    );
    let current_result = Signal::derive(move || {
        let scope = client_scope.get();
        let expected = user_creation_scope(token.get().as_deref(), tenant.get());
        current_user_details_result(
            user_resource.get(),
            scope.is_ready() && can_read.get(),
            scope.generation,
            read_revision.get(),
            &current_user_id(),
            expected.as_ref(),
        )
    });

    let role_history_href = Signal::derive(move || {
        let current = client_scope.get();
        if !current.is_ready() {
            return None;
        }
        let base = role_history_route?.get()?;
        let snapshot = current_result.get()?.ok()?;
        if !snapshot.role_history_allowed {
            return None;
        }
        let scope = user_creation_scope(token.get().as_deref(), tenant.get())?;
        if snapshot.scope.as_ref() != Some(&scope) {
            return None;
        }
        let user = snapshot.user?;
        if !matches_user_identity(&current_user_id(), &user.id) {
            return None;
        }
        let user_id = user.id.parse::<uuid::Uuid>().ok()?.to_string();
        let query = encode_ui_query_pairs(&[(AdminQueryKey::HistoryUserId.as_str(), &user_id)]);
        Some(format!("{base}?{query}"))
    });

    let (is_editing, set_is_editing) = signal(false);
    let edit_name = signal(String::new());
    let edit_role = signal(String::new());
    let edit_status = signal(String::new());
    let (edit_baseline, set_edit_baseline) = signal(None::<UserEditBaseline>);
    let (edit_revision, set_edit_revision) = signal(0_u64);
    let (role_choices, set_role_choices) = signal(RoleChoicesState::Loading);
    let (form_state, set_form_state) = signal(FormState::idle());

    let (delete_intent, set_delete_intent) = signal(None::<UserDetailsIntent>);
    let (delete_form_state, set_delete_form_state) = signal(FormState::idle());

    let close_edit = move || {
        set_is_editing.set(false);
        set_edit_baseline.set(None);
        edit_name.1.set(String::new());
        edit_role.1.set(String::new());
        edit_status.1.set(String::new());
        set_role_choices.set(RoleChoicesState::Loading);
        set_form_state.set(FormState::idle());
    };
    let cancel_edit = Callback::new(move |_| {
        if !form_state.get_untracked().is_submitting {
            close_edit();
        }
    });

    let observed_user = move || {
        let generation = client_scope.try_get_untracked()?.generation;
        let snapshot = current_result.try_get_untracked()??.ok()?;
        let user = snapshot.user?;
        let intent = UserDetailsIntent {
            id: user.id.clone(),
            scope: snapshot.scope?,
            generation,
            token: token.get_untracked(),
            tenant: tenant.get_untracked(),
        };
        intent_is_current(&intent).then_some((intent, user))
    };

    Effect::new(move |_| {
        current_user_id();
        token.track();
        tenant.track();
        client_scope.track();
        can_read.track();
        set_form_state.update(|state| {
            if !state.is_submitting {
                *state = FormState::idle();
            }
        });
        if edit_baseline.with_untracked(|value| {
            value
                .as_ref()
                .is_some_and(|baseline| !intent_is_current(&baseline.intent))
        }) {
            close_edit();
        }
        if delete_intent.with_untracked(|value| {
            value
                .as_ref()
                .is_some_and(|intent| !intent_is_current(intent))
        }) {
            set_delete_intent.set(None);
            set_delete_form_state.set(FormState::idle());
        }
    });

    let refresh_role_choices =
        Callback::new(move |(intent, revision): (UserDetailsIntent, u64)| {
            set_role_choices.set(RoleChoicesState::Loading);
            spawn_local(async move {
                let result = match uuid::Uuid::parse_str(&intent.id) {
                    Ok(user_id) => fetch_user_role_choices(
                        intent.token.clone(),
                        intent.tenant.clone(),
                        intent.scope.clone(),
                        Some(user_id),
                    )
                    .await
                    .ok(),
                    Err(_) => None,
                };
                let current = edit_baseline.try_with_untracked(|baseline| {
                    baseline
                        .as_ref()
                        .is_some_and(|baseline| baseline.revision == revision)
                }) == Some(true);
                if current && intent_is_current(&intent) {
                    set_role_choices.set(match result {
                        Some(choices) => RoleChoicesState::Ready(choices),
                        None => RoleChoicesState::Unavailable,
                    });
                }
            });
        });

    let retry_role_choices = Callback::new(move |_| {
        if form_state.get_untracked().is_submitting
            || !role_choices.with_untracked(|state| matches!(state, RoleChoicesState::Unavailable))
        {
            return;
        }
        if let Some(baseline) = edit_baseline.get_untracked()
            && intent_is_current(&baseline.intent)
        {
            refresh_role_choices.run((baseline.intent, baseline.revision));
        }
    });

    let save_user = Callback::new(move |_| {
        if form_state.get_untracked().is_submitting || delete_intent.get_untracked().is_some() {
            return;
        }
        let Some(baseline) = edit_baseline.get_untracked() else {
            return;
        };
        if !intent_is_current(&baseline.intent) {
            close_edit();
            return;
        }
        let selected = edit_role.0.get_untracked();
        let role_target = if selected == KEEP_CURRENT_ROLE {
            None
        } else {
            let target = role_choices.with_untracked(|state| match state {
                RoleChoicesState::Ready(choices) => selected_user_role(choices, &selected),
                RoleChoicesState::Loading | RoleChoicesState::Unavailable => None,
            });
            let Some(target) = target else {
                set_form_state.set(FormState::with_form_error(t_local(
                    "users.detail.roleSelectionExpired",
                    "Role selection is unavailable. Reopen the editor and select again.",
                )));
                return;
            };
            Some(target)
        };
        let Some(input) = prepare_update_user_input(
            &baseline.form,
            edit_name.0.get_untracked(),
            edit_status.0.get_untracked(),
            role_target,
        ) else {
            close_edit();
            return;
        };
        let intent = baseline.intent;
        let revision = baseline.revision;

        set_form_state.set(FormState::submitting());

        spawn_local(async move {
            if !intent_is_current(&intent) {
                return;
            }
            let result = update_user_details(
                intent.token.clone(),
                intent.tenant.clone(),
                intent.scope.clone(),
                intent.id.clone(),
                input,
            )
            .await;
            let current = edit_baseline.try_with_untracked(|value| {
                value
                    .as_ref()
                    .is_some_and(|baseline| baseline.revision == revision)
            }) == Some(true);
            if !current || !intent_is_current(&intent) {
                return;
            }
            // Never reopen the previous snapshot, even on a lost receipt.
            batch(move || {
                reload_user();
                close_edit();
                if result.is_err() {
                    set_form_state.set(FormState::with_form_error(t_local(
                        "users.detail.updateUnconfirmed",
                        "Update not confirmed. Review the refreshed account before editing again.",
                    )));
                }
            });
        });
    });

    let open_delete = Callback::new(move |_| {
        if !is_editing.get_untracked()
            && !delete_form_state.get_untracked().is_submitting
            && delete_intent.with_untracked(Option::is_none)
            && let Some((intent, _)) = observed_user()
        {
            set_delete_form_state.set(FormState::idle());
            set_delete_intent.set(Some(intent));
        }
    });

    let confirm_delete = {
        let navigate = navigate.clone();
        Callback::new(move |_| {
            if delete_form_state.get_untracked().is_submitting {
                return;
            }
            let Some(intent) = delete_intent.get_untracked() else {
                return;
            };
            if !intent_is_current(&intent) {
                set_delete_intent.set(None);
                return;
            }
            set_delete_form_state.set(FormState::submitting());

            let navigate_to_users = navigate.clone();
            spawn_local(async move {
                if !intent_is_current(&intent) {
                    return;
                }
                let result = delete_user_details(
                    intent.token.clone(),
                    intent.tenant.clone(),
                    intent.scope.clone(),
                    intent.id.clone(),
                )
                .await;
                if delete_intent.try_with_untracked(|value| value.as_ref() == Some(&intent))
                    != Some(true)
                    || !intent_is_current(&intent)
                {
                    return;
                }
                let confirmed = result.is_ok();
                batch(move || {
                    reload_user();
                    set_delete_intent.set(None);
                    set_delete_form_state.set(FormState::idle());
                    if !confirmed {
                        set_form_state.set(FormState::with_form_error(t_local(
                            "users.detail.deleteUnconfirmed",
                            "Account deactivation not confirmed. Review the refreshed account before trying again.",
                        )));
                    }
                });
                if confirmed {
                    navigate_to_users("/users", Default::default());
                }
            });
        })
    };

    view! {
        <section class="flex flex-1 flex-col p-4 md:px-6">
            <PageHeader
                title=t_local("users.detail.title", "User profile")
                subtitle=t_local("users.detail.subtitle", "User details from GraphQL.")
                eyebrow=t_local("app.nav.users", "Users")
                actions=view! {
                    <A href="/users" attr:class="inline-flex h-9 items-center rounded-md border border-input px-3 text-sm hover:bg-accent">
                        {t_local("users.detail.back", "Back to users")}
                    </A>
                    <Suspense fallback=|| ()>
                    {move || (!is_editing.get() && delete_intent.with(Option::is_none))
                        .then(|| role_history_href.get()).flatten().map(|href| view! {
                            <a href=href class="inline-flex h-9 items-center rounded-md border border-input px-3 text-sm hover:bg-accent">
                                {t_local("users.detail.roleHistory", "Role history")}
                            </a>
                        })}
                    <Show when=move || !is_editing.get()
                        && current_result.with(|response| response.as_ref().is_some_and(|result|
                            result.as_ref().is_ok_and(|snapshot| snapshot.user.is_some() && snapshot.scope.is_some())
                        ))>
                        <Button
                            on_click=move |_| {
                                if delete_intent.get_untracked().is_some() {
                                    return;
                                }
                                if let Some((intent, user)) = observed_user() {
                                    let user = graphql_user_view(user, String::new());
                                    let (_, set_n) = edit_name;
                                    let (_, set_r) = edit_role;
                                    let (_, set_s) = edit_status;
                                    set_n.set(user.edit_form.name.clone());
                                    set_r.set(KEEP_CURRENT_ROLE.to_string());
                                    set_s.set(choice_value(&user.edit_form.status, STATUS_OPTIONS));
                                    let revision = edit_revision.get_untracked().wrapping_add(1);
                                    set_edit_revision.set(revision);
                                    set_edit_baseline.set(Some(UserEditBaseline {
                                        intent: intent.clone(),
                                        form: user.edit_form,
                                        revision,
                                    }));
                                    set_form_state.set(FormState::idle());
                                    set_is_editing.set(true);
                                    refresh_role_choices.run((intent, revision));
                                }
                            }
                            class="border border-input bg-transparent text-foreground hover:bg-accent hover:text-accent-foreground"
                        >
                            {t_local("users.detail.edit", "Edit")}
                        </Button>
                        <Button
                            on_click=open_delete
                            class="border border-destructive/30 bg-transparent text-destructive hover:bg-destructive/10"
                        >
                            {t_local("users.detail.delete", "Deactivate account")}
                        </Button>
                    </Show>
                    </Suspense>
                    <Show when=move || is_editing.get()>
                        <Button
                            on_click=save_user
                            disabled=Signal::derive(move || form_state.get().is_submitting || edit_role.0.with(String::is_empty))
                        >
                            {move || if form_state.get().is_submitting {
                                t_local("users.detail.saving", "Saving...")
                            } else {
                                t_local("users.detail.save", "Save")
                            }}
                        </Button>
                        <Button
                            on_click=cancel_edit
                            disabled=Signal::derive(move || form_state.get().is_submitting)
                            class="border border-input bg-transparent text-foreground hover:bg-accent hover:text-accent-foreground"
                        >
                            {t_local("users.detail.cancel", "Cancel")}
                        </Button>
                    </Show>
                }
                .into_any()
            />

            <Show when=move || form_state.get().form_error.is_some()>
                <div role="alert" class="mb-4 rounded-xl bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                    {move || form_state.get().form_error.unwrap_or_default()}
                </div>
            </Show>

            <Show when=move || delete_intent.with(Option::is_some)>
                <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/40">
                    <div class="w-full max-w-sm rounded-xl border border-border bg-card p-6 shadow-xl">
                        <h3 class="mb-2 text-lg font-semibold text-card-foreground">
                            {t_local("users.detail.deleteConfirmTitle", "Deactivate account?")}
                        </h3>
                        <p class="mb-4 text-sm text-muted-foreground">
                            {t_local("users.detail.deleteConfirmText", "The account will be deactivated and its sessions revoked. This does not physically delete the account.")}
                        </p>
                        <div class="flex gap-3">
                            <Button
                                on_click=confirm_delete
                                disabled=Signal::derive(move || delete_form_state.get().is_submitting)
                                class="flex-1 bg-destructive text-destructive-foreground hover:bg-destructive/90"
                            >
                                {move || if delete_form_state.get().is_submitting {
                                    t_local("users.detail.deleting", "Deactivating...")
                                } else {
                                    t_local("users.detail.confirmDelete", "Deactivate")
                                }}
                            </Button>
                            <Button
                                on_click=move |_| {
                                    if !delete_form_state.get_untracked().is_submitting {
                                        set_delete_intent.set(None);
                                    }
                                }
                                class="flex-1 border border-input bg-transparent text-foreground hover:bg-accent hover:text-accent-foreground"
                                disabled=Signal::derive(move || delete_form_state.get().is_submitting)
                            >
                                {t_local("users.detail.cancel", "Cancel")}
                            </Button>
                        </div>
                    </div>
                </div>
            </Show>

            <div class="rounded-xl border border-border bg-card p-6 shadow-sm">
                <h4 class="mb-4 text-lg font-semibold text-card-foreground">
                    {t_local("users.detail.section", "Profile")}
                </h4>
                <Suspense
                    fallback=move || view! {
                        <p class="text-sm text-muted-foreground">
                            {t_local("users.detail.loading", "Loading...")}
                        </p>
                    }
                >
                    {move || match current_result.get() {
                        None if !can_read.get() => view! {
                            <p role="alert" class="text-sm text-destructive">
                                {t_local("users.detail.accessDenied", "You do not have permission to read this user.")}
                            </p>
                        }.into_any(),
                        None => view! {
                            <p class="text-sm text-muted-foreground">
                                {t_local("users.detail.pending", "Waiting for response...")}
                            </p>
                        }
                        .into_any(),
                        Some(Ok(response)) => {
                            if let Some(user) = response.user {
                                let user = graphql_user_view(
                                    user,
                                    t_local("users.placeholderDash", "—"),
                                );
                                let email = user.email;
                                let name_display = user.name;
                                let role_display = user.role;
                                let status_display = user.status;
                                let tenant_display = user.tenant_name;
                                let created_at = user.created_at;
                                let id = user.id;

                                view! {
                                    <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
                                        <div>
                                            <span class="text-xs text-muted-foreground">
                                                {t_local("users.detail.email", "Email")}
                                            </span>
                                            <p class="mt-1 text-sm text-foreground">{email}</p>
                                        </div>
                                        <div>
                                            <label for="edit-user-name" class="text-xs text-muted-foreground">
                                                {t_local("users.detail.name", "Name")}
                                            </label>
                                            <Show
                                                when=move || is_editing.get()
                                                fallback={
                                                    let v = name_display.clone();
                                                    move || view! { <p class="mt-1 text-sm text-foreground">{v.clone()}</p> }
                                                }
                                            >
                                                <div class="mt-1">
                                                    <FormInput
                                                        id="edit-user-name" name="name" value=edit_name.0
                                                        on_input=move |value: String| edit_name.1.set(value)
                                                        placeholder="Full name" autocomplete="off" omit_initial_value=true
                                                        disabled=Signal::derive(move || form_state.get().is_submitting)
                                                    />
                                                </div>
                                            </Show>
                                        </div>
                                        <div>
                                            <span class="text-xs text-muted-foreground">
                                                {t_local("users.detail.role", "Role")}
                                            </span>
                                            <Show
                                                when=move || is_editing.get()
                                                fallback={
                                                    let v = role_display.clone();
                                                    move || view! { <p class="mt-1 text-sm text-foreground">{v.clone()}</p> }
                                                }
                                            >
                                                <div class="mt-1">
                                                    <Select
                                                        options=Signal::derive(move || {
                                                            let current = edit_baseline.with(|baseline| {
                                                                baseline.as_ref().map(|baseline| baseline.form.role.clone())
                                                            }).unwrap_or_default();
                                                            let mut options = vec![SelectOption::new(
                                                                KEEP_CURRENT_ROLE,
                                                                format!(
                                                                    "{} ({current})",
                                                                    t_local("users.detail.keepRole", "Keep current role"),
                                                                ),
                                                            )];
                                                            role_choices.with(|state| {
                                                                if let RoleChoicesState::Ready(choices) = state {
                                                                    options.extend(choices.iter()
                                                                        .filter(|choice| !choice.slug.eq_ignore_ascii_case(&current))
                                                                        .map(|choice| SelectOption::new(
                                                                            choice.id.to_string(), choice.display_name.clone(),
                                                                        )));
                                                                }
                                                            });
                                                            options
                                                        })
                                                        disabled=Signal::derive(move || role_choices.with(|state|
                                                            matches!(state, RoleChoicesState::Loading)
                                                        ) || form_state.get().is_submitting)
                                                        placeholder=t_local("users.detail.chooseRoleOrKeep", "Select a role or keep the current role")
                                                        value=edit_role.0
                                                        set_value=edit_role.1
                                                    />
                                                    <Show when=move || role_choices.with(|state|
                                                        matches!(state, RoleChoicesState::Loading)
                                                    )>
                                                        <p role="status" class="mt-1 text-xs text-muted-foreground">
                                                            {t_local("users.detail.loadingRoleChoices", "Checking available roles...")}
                                                        </p>
                                                    </Show>
                                                    <Show when=move || role_choices.with(|state|
                                                        matches!(state, RoleChoicesState::Unavailable)
                                                    )>
                                                        <div class="mt-1 flex items-center gap-2">
                                                            <p role="status" class="text-xs text-muted-foreground">
                                                                {t_local("users.detail.roleChoicesUnavailable", "Role choices are unavailable. Choose “Keep current role” to save other fields.")}
                                                            </p>
                                                            <Button
                                                                on_click=retry_role_choices
                                                                disabled=Signal::derive(move || form_state.get().is_submitting)
                                                                class="border border-input bg-transparent text-foreground hover:bg-accent hover:text-accent-foreground"
                                                            >
                                                                {t_local("users.detail.retryRoleChoices", "Retry")}
                                                            </Button>
                                                        </div>
                                                    </Show>
                                                </div>
                                            </Show>
                                        </div>
                                        <div>
                                            <span class="text-xs text-muted-foreground">
                                                {t_local("users.detail.status", "Status")}
                                            </span>
                                            <Show
                                                when=move || is_editing.get()
                                                fallback={
                                                    let v = status_display.clone();
                                                    move || view! { <p class="mt-1 text-sm text-foreground">{v.clone()}</p> }
                                                }
                                            >
                                                <div class="mt-1">
                                                    <Select
                                                        options=Signal::derive(move || edit_baseline.with(|baseline| {
                                                            let current = baseline.as_ref()
                                                                .map_or("", |baseline| baseline.form.status.as_str());
                                                            edit_choices(current, STATUS_OPTIONS)
                                                        }))
                                                        value=edit_status.0
                                                        set_value=edit_status.1
                                                    />
                                                </div>
                                            </Show>
                                        </div>
                                        <div>
                                            <span class="text-xs text-muted-foreground">
                                                "Tenant"
                                            </span>
                                            <p class="mt-1 text-sm text-foreground">{tenant_display}</p>
                                        </div>
                                        <div>
                                            <span class="text-xs text-muted-foreground">
                                                {t_local("users.detail.createdAt", "Created")}
                                            </span>
                                            <p class="mt-1 text-sm text-foreground">{created_at}</p>
                                        </div>
                                        <div>
                                            <span class="text-xs text-muted-foreground">
                                                {t_local("users.detail.id", "User ID")}
                                            </span>
                                            <p class="mt-1 text-sm text-foreground">{id}</p>
                                        </div>
                                    </div>
                                }
                                .into_any()
                            } else {
                                view! {
                                    <div class="rounded-xl bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                                        {t_local("users.detail.empty", "User not found.")}
                                    </div>
                                }
                                .into_any()
                            }
                        }
                        Some(Err(kind)) => view! {
                            <div role="alert" class="rounded-xl bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                                <p>{t_local("users.detail.loadError", "Failed to load this user. Check API availability and access permissions.")}</p>
                                <p>{locale.with_value(|value| localized_auth_transport_error(value.as_deref(), kind))}</p>
                                <Button on_click=move |_| reload_user()>
                                    {t_local("users.detail.reload", "Reload")}
                                </Button>
                            </div>
                        }
                        .into_any(),
                    }}
                </Suspense>
            </div>
        </section>
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn previous_read_is_not_published_after_scope_or_route_change() {
        let read = || {
            Some((
                7,
                1,
                "original".to_string(),
                Err(AuthTransportErrorKind::Unknown),
            ))
        };
        assert!(current_user_details_result(read(), true, 7, 1, "original", None).is_some());
        assert!(current_user_details_result(read(), false, 7, 1, "original", None).is_none());
        assert!(current_user_details_result(read(), true, 8, 1, "original", None).is_none());
        assert!(current_user_details_result(read(), true, 7, 2, "original", None).is_none());
        assert!(current_user_details_result(read(), true, 7, 1, "another", None).is_none());
    }

    #[test]
    fn successful_snapshot_requires_matching_tenant_session_scope() {
        let scope = UserAdminScope::Graphql {
            tenant_slug: Some("a".to_string()),
            session_id: uuid::Uuid::from_u128(1),
        };
        let other = UserAdminScope::Graphql {
            tenant_slug: Some("b".to_string()),
            session_id: uuid::Uuid::from_u128(1),
        };
        let read = || {
            Some((
                7,
                1,
                "original".to_string(),
                Ok(UserDetailsSnapshot {
                    user: None,
                    scope: Some(scope.clone()),
                    role_history_allowed: false,
                }),
            ))
        };
        assert!(
            current_user_details_result(read(), true, 7, 1, "original", Some(&scope))
                .unwrap()
                .is_ok()
        );
        assert!(
            current_user_details_result(read(), true, 7, 1, "original", Some(&other))
                .unwrap()
                .is_err()
        );
        assert!(
            current_user_details_result(read(), true, 7, 1, "original", None)
                .unwrap()
                .is_err()
        );
    }
}
