use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::model::ClientAuthScope;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{
    Badge, BadgeVariant, Button as DesignButton, ButtonVariant, Select, SelectOption, Size,
};
use uuid::Uuid;

use crate::core::{
    InviteDraftError, UserDirectoryAccess, invite_identity, invite_is_revocable,
    invite_issue_matches, invite_link, invite_revoke_matches, prepare_invite_input,
};
use crate::i18n::{auth_transport_error_message, t};
use crate::model::{UserAdminScope, UserInviteStatus, UserRoleChoice};
use crate::transport::{
    fetch_invite_role_choices, fetch_user_invites, issue_user_invite, revoke_user_invite,
    user_creation_scope,
};
use crate::ui::components::{Button, Input};

/// Absolute origin for building shareable invite links (browser only).
fn current_origin() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|window| window.location().origin().ok())
            .unwrap_or_default()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        String::new()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct InviteScope {
    client: ClientAuthScope,
    request: UserAdminScope,
    actor: Uuid,
    token: String,
    tenant: String,
    access: UserDirectoryAccess,
}

#[component]
pub fn UserInvites() -> impl IntoView {
    let access = super::users::use_user_directory_access();
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    // Recreate the component (including list, drafts and the one-time link)
    // whenever its verified authority observation changes.
    let observation = Memo::new(move |previous: Option<&(u64, Option<InviteScope>)>| {
        let scope = (|| {
            let client = auth.client_scope();
            let access = access.get();
            if !client.is_ready() || !access.can_open() {
                return None;
            }
            let token = token.get()?;
            let tenant = tenant.get().filter(|tenant| !tenant.trim().is_empty())?;
            let request = user_creation_scope(Some(&token), Some(tenant.clone()))?;
            let actor = auth.user().with(|user| {
                user.as_ref()?
                    .id
                    .parse::<Uuid>()
                    .ok()
                    .filter(|id| !id.is_nil())
            })?;
            Some(InviteScope {
                client,
                request,
                actor,
                token,
                tenant,
                access,
            })
        })();
        match previous {
            Some((revision, previous_scope)) if *previous_scope == scope => (*revision, scope),
            Some((revision, _)) => match revision.checked_add(1) {
                Some(next) => (next, scope),
                None => (*revision, None),
            },
            None => (0, scope),
        }
    });
    view! {
        <For
            each=move || {
                let (revision, scope) = observation.get();
                scope.map(|scope| (revision, scope))
            }
            key=|(revision, _)| *revision
            children=move |(revision, scope)| {
                let is_current = Signal::derive(move || {
                    observation.try_with(|current| current.0 == revision && current.1.is_some()) == Some(true)
                });
                view! { <ScopedUserInvites scope=scope is_current=is_current /> }
            }
        />
    }
}

#[component]
fn ScopedUserInvites(scope: InviteScope, is_current: Signal<bool>) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = StoredValue::new(route_context.locale);
    let t_local =
        move |key: &str, fallback: &str| locale.with_value(|l| t(l.as_deref(), key, fallback));
    let access = scope.access;
    let scope = StoredValue::new(scope);

    let (refresh_counter, set_refresh_counter) = signal(0u64);
    // A create-only operator may issue a Customer link without reading the ledger.
    // Use a server-resolvable Resource inside the Async admin layout.
    let invites_resource = Resource::new(
        move || refresh_counter.get(),
        move |generation| {
            let request = scope
                .try_get_value()
                .filter(|_| access.can_list && is_current.try_get_untracked() == Some(true));
            async move {
                let result = match request {
                    Some(request) => fetch_user_invites(
                        request.request,
                        Some(request.token),
                        Some(request.tenant),
                    )
                    .await
                    .map_err(|error| error.to_string()),
                    None => Ok(Vec::new()),
                };
                (generation, result)
            }
        },
    );
    let (show_invite_modal, set_show_invite_modal) = signal(false);
    let (invite_email, set_invite_email) = signal(String::new());
    let (invite_role, set_invite_role) = signal(String::new());
    let (draft_error, set_draft_error) = signal(None::<InviteDraftError>);
    let (draft_id, set_draft_id) = signal(0u64);
    let (role_choices, set_role_choices) = signal(None::<Vec<UserRoleChoice>>);
    let (loading_roles, set_loading_roles) = signal(false);
    let (write_pending, set_write_pending) = signal(false);
    let (issue_unconfirmed, set_issue_unconfirmed) = signal(false);
    let (issued_link, set_issued_link) = signal(Option::<String>::None);
    let (revoke_unconfirmed, set_revoke_unconfirmed) = signal(false);

    let refresh_invites = Callback::new(move |_| {
        if access.can_list
            && is_current.get_untracked()
            && !write_pending.get_untracked()
            && !show_invite_modal.get_untracked()
        {
            set_revoke_unconfirmed.set(false);
            set_refresh_counter.update(|value| *value += 1);
        }
    });

    let open_invite_modal = Callback::new(move |_| {
        if !access.can_create
            || !is_current.get_untracked()
            || write_pending.get_untracked()
            || show_invite_modal.get_untracked()
        {
            return;
        }
        set_invite_email.set(String::new());
        set_invite_role.set(String::new());
        set_draft_error.set(None);
        let Some(generation) = draft_id.get_untracked().checked_add(1) else {
            return;
        };
        set_draft_id.set(generation);
        set_role_choices.set(None);
        set_issue_unconfirmed.set(false);
        set_issued_link.set(None);
        set_show_invite_modal.set(true);
        if access.can_manage {
            set_loading_roles.set(true);
            let request = scope.get_value();
            spawn_local(async move {
                let choices = fetch_invite_role_choices(
                    request.request,
                    Some(request.token),
                    Some(request.tenant),
                )
                .await;
                if is_current.try_get_untracked() == Some(true)
                    && show_invite_modal.try_get_untracked() == Some(true)
                    && draft_id.try_get_untracked() == Some(generation)
                {
                    set_role_choices.set(choices.ok());
                    set_loading_roles.set(false);
                }
            });
        }
    });

    let close_invite_modal = Callback::new(move |_| {
        if !write_pending.get_untracked() {
            set_show_invite_modal.set(false);
            set_issued_link.set(None);
        }
    });

    let role_options = Signal::derive(move || {
        let mut options = vec![SelectOption::new(
            "",
            t_local("users.invites.defaultRole", "Default (Customer)"),
        )];
        role_choices.with(|choices| {
            if let Some(choices) = choices {
                options.extend(choices.iter().map(|choice| {
                    SelectOption::new(
                        choice.id.to_string(),
                        format!("{} ({})", choice.display_name, choice.slug),
                    )
                }));
            }
        });
        options
    });

    let issue_action = Callback::new(move |_| {
        if !access.can_create
            || !is_current.get_untracked()
            || !show_invite_modal.get_untracked()
            || write_pending.get_untracked()
            || issue_unconfirmed.get_untracked()
            || issued_link.with_untracked(Option::is_some)
        {
            return;
        }
        let input = role_choices.with_untracked(|choices| {
            prepare_invite_input(
                access,
                &invite_email.get_untracked(),
                &invite_role.get_untracked(),
                choices.as_deref().unwrap_or_default(),
            )
        });
        let input = match input {
            Ok(input) => input,
            Err(error) => {
                set_draft_error.set(Some(error));
                return;
            }
        };
        let request = scope.get_value();

        set_write_pending.set(true);
        set_draft_error.set(None);
        spawn_local(async move {
            let result = issue_user_invite(
                request.request,
                Some(request.token),
                Some(request.tenant.clone()),
                input.clone(),
            )
            .await;
            if is_current.try_get_untracked() != Some(true)
                || write_pending.try_get_untracked() != Some(true)
            {
                return;
            }
            let link = result
                .ok()
                .filter(|issued| invite_issue_matches(&input, request.actor, issued))
                .and_then(|issued| invite_link(&current_origin(), &issued.token, &request.tenant));
            set_issue_unconfirmed.set(link.is_none());
            set_issued_link.set(link);
            if access.can_list {
                set_refresh_counter.update(|value| *value += 1);
            }
            set_write_pending.set(false);
        });
    });

    let revoke_action = Callback::new(move |(id, row_generation): (Uuid, u64)| {
        if !access.can_manage
            || !is_current.get_untracked()
            || write_pending.get_untracked()
            || show_invite_modal.get_untracked()
            || refresh_counter.get_untracked() != row_generation
        {
            return;
        }
        let request = scope.get_value();
        set_write_pending.set(true);
        set_revoke_unconfirmed.set(false);
        spawn_local(async move {
            let result = revoke_user_invite(
                request.request,
                Some(request.token),
                Some(request.tenant),
                id.to_string(),
            )
            .await;
            if is_current.try_get_untracked() != Some(true)
                || write_pending.try_get_untracked() != Some(true)
            {
                return;
            }
            set_revoke_unconfirmed
                .set(!result.is_ok_and(|receipt| invite_revoke_matches(id, &receipt)));
            set_refresh_counter.update(|value| *value += 1);
            set_write_pending.set(false);
        });
    });

    view! {
        <div class="rounded-xl border border-border bg-card p-6 shadow-sm">
            <div class="mb-4 flex items-center justify-between gap-3">
                <h4 class="text-lg font-semibold text-card-foreground">
                    {t_local("users.invites.title", "Invitations")}
                </h4>
                <div class="flex flex-wrap gap-2">
                    {access.can_list.then(|| view! {
                        <Button on_click=refresh_invites disabled=Signal::derive(move || write_pending.get() || show_invite_modal.get())
                            class="border border-input bg-transparent text-foreground hover:bg-accent">
                            {t_local("users.refresh", "Refresh")}
                        </Button>
                    })}
                    {access.can_create.then(|| view! {
                        <Button on_click=open_invite_modal disabled=Signal::derive(move || write_pending.get() || show_invite_modal.get())>
                            {t_local("users.invites.issueButton", "Invite user")}
                        </Button>
                    })}
                </div>
            </div>
            <p class="mb-4 text-sm text-muted-foreground">
                {t_local(
                    "users.invites.subtitle",
                    "Invite links are single-use. Anyone with the link can create the invited account, so share it through a trusted channel.",
                )}
            </p>

            <Show when=move || revoke_unconfirmed.get()>
                <p role="alert" class="mb-4 rounded-xl bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                    {t_local("users.invites.revokeUnconfirmed", "Revocation was not confirmed. Check the refreshed list before trying again.")}
                </p>
            </Show>

            <Show when=move || access.can_list && is_current.get()>
            <Suspense fallback=move || {
                view! { <div class="h-10 animate-pulse rounded-lg bg-muted"></div> }
            }>
                {move || match invites_resource.get()
                    .filter(|(generation, _)| *generation == refresh_counter.get())
                    .map(|(_, result)| result) {
                    None => {
                        view! { <div class="h-10 animate-pulse rounded-lg bg-muted"></div> }
                            .into_any()
                    }
                    Some(Ok(invites)) if invites.is_empty() => {
                        view! {
                            <p class="text-sm text-muted-foreground">
                                {t_local("users.invites.empty", "No invitations yet")}
                            </p>
                        }
                            .into_any()
                    }
                    Some(Ok(invites)) => {
                        let row_generation = refresh_counter.get_untracked();
                        view! {
                            <div class="space-y-2">
                                {invites
                                    .into_iter()
                                    .map(|invite| {
                                        let revocable = invite_identity(&invite)
                                            .filter(|_| access.can_manage && invite_is_revocable(&invite));
                                        let (variant, label) = match invite.status {
                                            UserInviteStatus::Issued => (BadgeVariant::Success, t_local("users.invites.issued", "Issued")),
                                            UserInviteStatus::Used => (BadgeVariant::Default, t_local("users.invites.used", "Used")),
                                            UserInviteStatus::Expired => (BadgeVariant::Default, t_local("users.invites.expired", "Expired")),
                                            UserInviteStatus::Revoked => (BadgeVariant::Default, t_local("users.invites.revoked", "Revoked")),
                                        };
                                        view! {
                                            <div class="flex flex-wrap items-center gap-3 rounded-lg border border-border px-4 py-3">
                                                <span class="font-medium text-foreground">
                                                    {invite.email}
                                                </span>
                                                <span class="text-xs font-mono uppercase bg-muted text-muted-foreground px-2 py-0.5 rounded">
                                                    {invite.role}
                                                </span>
                                                <Badge variant=variant>{label}</Badge>
                                                <span class="text-xs text-muted-foreground font-mono">
                                                    {format!(
                                                        "{} {}",
                                                        t_local("users.invites.expires", "Expires"),
                                                        invite.expires_at,
                                                    )}
                                                </span>
                                                <span class="flex-1"></span>
                                                {revocable.map(|id| view! {
                                                    <DesignButton variant=ButtonVariant::Ghost size=Size::Xs
                                                        class="text-destructive hover:underline"
                                                        disabled=Signal::derive(move || write_pending.get() || show_invite_modal.get())
                                                        on_click=Box::new(move || revoke_action.run((id, row_generation)))
                                                    >
                                                        {t_local("users.invites.revoke", "Revoke")}
                                                    </DesignButton>
                                                })}
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                            .into_any()
                    }
                    Some(Err(err)) => {
                        view! {
                            <div class="rounded-xl bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                                {format!(
                                    "{}: {}",
                                    t_local(
                                        "users.invites.loadError",
                                        "Failed to load invitations",
                                    ),
                                    locale.with_value(|locale| auth_transport_error_message(locale.as_deref(), &err)),
                                )}
                            </div>
                        }
                            .into_any()
                    }
                }}
            </Suspense>
            </Show>

            <Show when=move || access.can_create && is_current.get() && show_invite_modal.get()>
                <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/40">
                    <div class="w-full max-w-md rounded-xl border border-border bg-card p-6 shadow-xl">
                        <h3 class="mb-4 text-lg font-semibold text-card-foreground">
                            {t_local("users.invites.issueTitle", "Invite a user")}
                        </h3>

                        {move || draft_error.get().map(|error| view! {
                            <p role="alert" class="mb-4 text-sm text-destructive">
                                {match error {
                                    InviteDraftError::MissingEmail => t_local("users.invites.errorRequired", "Email is required."),
                                    InviteDraftError::RoleUnavailable => t_local("users.invites.roleUnavailable", "This role is not available. Choose another role or reopen the form."),
                                }}
                            </p>
                        })}

                        {move || match issued_link.get() {
                            Some(link) => {
                                view! {
                                    <div class="space-y-4">
                                        <p class="text-sm text-muted-foreground">
                                            {t_local(
                                                "users.invites.issuedNotice",
                                                "Copy this link now — it is shown only once and works a single time:",
                                            )}
                                        </p>
                                        <code class="block break-all rounded-lg bg-muted px-3 py-2 text-xs">
                                            {link}
                                        </code>
                                        <Button on_click=close_invite_modal class="w-full">
                                            {t_local("users.invites.done", "Done")}
                                        </Button>
                                    </div>
                                }
                                    .into_any()
                            }
                            None if issue_unconfirmed.get() => {
                                view! {
                                    <p role="alert" class="mb-4 text-sm text-destructive">
                                        {t_local("users.invites.issueUnconfirmed", "No invite link was confirmed. Check the invitation list or ask someone with access before creating another.")}
                                    </p>
                                    <Button on_click=close_invite_modal class="w-full">
                                        {t_local("users.invites.done", "Done")}
                                    </Button>
                                }.into_any()
                            }
                            None => {
                                view! {
                                    <fieldset disabled=write_pending class="space-y-4">
                                        <Input
                                            value=invite_email
                                            set_value=set_invite_email
                                            placeholder="teammate@example.com"
                                            type_="email"
                                            label=t_local("users.invites.emailLabel", "Email")
                                        />
                                        {access.can_manage.then(|| view! {
                                            <label for="invite-role" class="text-sm font-medium">
                                                {t_local("users.invites.roleLabel", "Role (optional)")}
                                            </label>
                                            <Select id="invite-role" options=role_options
                                                value=invite_role set_value=set_invite_role
                                                disabled=Signal::derive(move || write_pending.get() ||
                                                    role_choices.with(|roles| roles.as_ref().is_none_or(Vec::is_empty))) />
                                            {move || {
                                                let status = if loading_roles.get() {
                                                    Some(t_local("users.invites.rolesLoading", "Checking which roles can be invited..."))
                                                } else if role_choices.with(Option::is_none) {
                                                    Some(t_local("users.invites.rolesUnavailable", "Role choices are unavailable. You can still request a default Customer invite."))
                                                } else {
                                                    None
                                                };
                                                status.map(|message| view! { <p role="status" class="text-xs text-muted-foreground">{message}</p> })
                                            }}
                                        })}
                                        <div class="mt-6 flex gap-3">
                                            <Button
                                                on_click=issue_action
                                                disabled=write_pending.into()
                                                class="flex-1"
                                            >
                                                {move || if write_pending.get() {
                                                    t_local("users.invites.issuing", "Issuing...")
                                                } else {
                                                    t_local("users.invites.issueSubmit", "Create invite link")
                                                }}
                                            </Button>
                                            <Button
                                                on_click=close_invite_modal
                                                class="border border-input bg-transparent text-foreground hover:bg-accent hover:text-accent-foreground"
                                            >
                                                {t_local("users.invites.cancel", "Cancel")}
                                            </Button>
                                        </div>
                                    </fieldset>
                                }
                                    .into_any()
                            }
                        }}
                    </div>
                </div>
            </Show>
        </div>
    }
}
