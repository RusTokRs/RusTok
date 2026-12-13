use leptos::prelude::*;
use rustok_forms_leptos::{FormField, FormInput, FormLabel};
use leptos::task::spawn_local;
use rustok_auth_ui::model::ClientAuthScope;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_grid::GridColumnDef;
use rustok_grid_leptos::{DataGrid, GridCursorPagination};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{
    Badge, BadgeVariant, Button as DesignButton, ButtonVariant, Dialog, DialogContent,
    DialogDescription, DialogFooter, DialogHeader, DialogTitle, Input as DesignInput, Select,
    SelectOption, Size,
};
use uuid::Uuid;

use crate::core::{
    InviteDraftError, UserDirectoryAccess, invite_is_revocable, invite_issue_matches, invite_link,
    invite_revoke_matches, prepare_invite_input, prepare_invite_ledger_filters,
};
use crate::i18n::{auth_transport_error_message, invite_instant_utc, invite_revoke_description, t};
use crate::model::{
    InviteLedgerFilters, UserAdminScope, UserInvite, UserInviteLedgerPage, UserInviteStatus,
    UserRoleChoice,
};
use crate::transport::{
    fetch_invite_ledger, fetch_invite_role_choices, issue_user_invite, revoke_user_invite,
    user_creation_scope,
};
use crate::ui::components::{Button};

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

#[derive(Default)]
struct LedgerNavigation {
    generation: u64,
    status: Option<UserInviteStatus>,
    filters: InviteLedgerFilters,
    // A previous page is requested using its original start cursor.
    cursors: Vec<Uuid>,
}

impl LedgerNavigation {
    fn refresh(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    fn restart(&mut self) {
        self.cursors.clear();
        self.refresh();
    }
}

fn ledger_status_label(status: UserInviteStatus) -> (&'static str, &'static str) {
    match status {
        UserInviteStatus::Issued => ("users.invites.issued", "Issued"),
        UserInviteStatus::Used => ("users.invites.used", "Used"),
        UserInviteStatus::Expired => ("users.invites.expired", "Expired"),
        UserInviteStatus::Revoked => ("users.invites.revoked", "Revoked"),
    }
}

fn invite_date_row(
    locale: StoredValue<Option<String>>,
    label: String,
    value: String,
) -> impl IntoView {
    let rendered = locale.with_value(|locale| invite_instant_utc(locale.as_deref(), &value));
    let title = value.clone();
    view! {
        <div class="flex flex-wrap gap-x-2">
            <dt class="text-muted-foreground">{label}</dt>
            <dd><time datetime=value title=title>{rendered}</time></dd>
        </div>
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

    let navigation = RwSignal::new(LedgerNavigation::default());
    // A create-only operator may issue a Customer link without reading the ledger.
    // Use a server-resolvable Resource inside the Async admin layout.
    let invites_resource = Resource::new(
        move || {
            navigation.with(|nav| {
                (
                    nav.generation,
                    nav.status,
                    nav.cursors.last().copied(),
                    nav.filters.clone(),
                )
            })
        },
        move |(generation, status, after, filters)| {
            let request = scope
                .try_get_value()
                .filter(|_| access.can_list && is_current.try_get_untracked() == Some(true));
            async move {
                let result = match request {
                    Some(request) => fetch_invite_ledger(
                        request.request,
                        Some(request.token),
                        Some(request.tenant),
                        status,
                        after,
                        filters,
                    )
                    .await
                    .map_err(|error| error.to_string()),
                    None => Ok(UserInviteLedgerPage::default()),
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
    let revoke_draft = RwSignal::new(None::<(UserInvite, u64)>);
    let revoke_open = Signal::derive(move || revoke_draft.with(Option::is_some));
    let ledger_busy =
        Signal::derive(move || write_pending.get() || show_invite_modal.get() || revoke_open.get());
    let revoke_outcome = RwSignal::new(None::<bool>);
    let (search_draft, set_search_draft) = signal(String::new());
    let (from_draft, set_from_draft) = signal(String::new());
    let (through_draft, set_through_draft) = signal(String::new());
    let (invalid_dates, set_invalid_dates) = signal(false);

    let apply_filters = move |clear: bool| {
        if !access.can_list || !is_current.get_untracked() || ledger_busy.get_untracked() {
            return;
        }
        let filters = if clear {
            set_from_draft.set(String::new());
            set_through_draft.set(String::new());
            InviteLedgerFilters::default()
        } else {
            let Ok(filters) = prepare_invite_ledger_filters(
                &search_draft.get_untracked(),
                &from_draft.get_untracked(),
                &through_draft.get_untracked(),
            ) else {
                set_invalid_dates.set(true);
                return;
            };
            filters
        };
        set_invalid_dates.set(false);
        set_search_draft.set(filters.search.clone().unwrap_or_default());
        navigation.update(|nav| {
            if nav.filters != filters {
                nav.filters = filters;
                nav.restart();
            }
        });
        revoke_outcome.set(None);
    };

    let refresh_invites = Callback::new(move |_| {
        if access.can_list && is_current.get_untracked() && !ledger_busy.get_untracked() {
            revoke_outcome.set(None);
            navigation.update(LedgerNavigation::restart);
        }
    });

    let change_filter = Callback::new(move |value: String| {
        if !access.can_list || !is_current.get_untracked() || ledger_busy.get_untracked() {
            return;
        }
        let filter = match value.as_str() {
            "all" => None,
            "issued" => Some(UserInviteStatus::Issued),
            "used" => Some(UserInviteStatus::Used),
            "expired" => Some(UserInviteStatus::Expired),
            "revoked" => Some(UserInviteStatus::Revoked),
            _ => return,
        };
        navigation.update(|nav| {
            if nav.status != filter {
                nav.status = filter;
                nav.restart();
            }
        });
        revoke_outcome.set(None);
    });

    let filter_options = Signal::derive(move || {
        let mut options = vec![SelectOption::new(
            "all",
            t_local("users.invites.allStatuses", "All statuses"),
        )];
        for (value, status) in [
            ("issued", UserInviteStatus::Issued),
            ("used", UserInviteStatus::Used),
            ("expired", UserInviteStatus::Expired),
            ("revoked", UserInviteStatus::Revoked),
        ] {
            let (key, fallback) = ledger_status_label(status);
            options.push(SelectOption::new(value, t_local(key, fallback)));
        }
        options
    });

    let open_invite_modal = Callback::new(move |_| {
        if !access.can_create || !is_current.get_untracked() || ledger_busy.get_untracked() {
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
                navigation.update(LedgerNavigation::refresh);
            }
            set_write_pending.set(false);
        });
    });

    let open_revoke_dialog = Callback::new(move |(invite, row_generation): (UserInvite, u64)| {
        if access.can_list
            && access.can_manage
            && is_current.get_untracked()
            && !ledger_busy.get_untracked()
            && navigation.with_untracked(|nav| nav.generation == row_generation)
            && invite_is_revocable(&invite)
        {
            revoke_outcome.set(None);
            revoke_draft.set(Some((invite, row_generation)));
        }
    });

    let close_revoke_dialog = Callback::new(move |_| {
        if is_current.try_get_untracked() == Some(true)
            && write_pending.try_get_untracked() == Some(false)
        {
            revoke_draft.set(None);
        }
    });

    let revoke_action = Callback::new(move |_| {
        if !access.can_manage
            || !access.can_list
            || !is_current.get_untracked()
            || write_pending.get_untracked()
            || show_invite_modal.get_untracked()
        {
            return;
        }
        let Some((invite, row_generation)) = revoke_draft.get_untracked() else {
            return;
        };
        if navigation.with_untracked(|nav| nav.generation != row_generation) {
            revoke_draft.set(None);
            return;
        }
        let Some(id) = invite
            .validated_id()
            .filter(|_| invite_is_revocable(&invite))
        else {
            return;
        };
        let request = scope.get_value();
        set_write_pending.set(true);
        revoke_outcome.set(None);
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
            revoke_outcome.set(Some(
                result.is_ok_and(|receipt| invite_revoke_matches(&invite, &receipt)),
            ));
            revoke_draft.set(None);
            navigation.update(LedgerNavigation::refresh);
            set_write_pending.set(false);
        });
    });

    let columns = StoredValue::new({
        let mut columns = vec![
            GridColumnDef::new("email", t_local("users.invites.emailLabel", "Email")).width(250),
            GridColumnDef::new("role", t_local("users.invites.roleColumn", "Role")).width(140),
            GridColumnDef::new("status", t_local("users.invites.status", "Status")).width(140),
            GridColumnDef::new("dates", t_local("users.invites.datesUtc", "Dates (UTC)"))
                .width(300),
        ];
        if access.can_manage {
            columns.push(
                GridColumnDef::new("actions", t_local("users.invites.actions", "Actions"))
                    .width(140),
            );
        }
        columns
    });

    view! {
        <div class="rounded-xl border border-border bg-card p-6 shadow-sm">
            <div class="mb-4 flex items-center justify-between gap-3">
                <h4 class="text-lg font-semibold text-card-foreground">
                    {t_local("users.invites.title", "Invitations")}
                </h4>
                <div class="flex flex-wrap gap-2">
                    {access.can_list.then(|| view! {
                        <Button on_click=refresh_invites disabled=ledger_busy
                            class="border border-input bg-transparent text-foreground hover:bg-accent">
                            {t_local("users.refresh", "Refresh")}
                        </Button>
                    })}
                    {access.can_create.then(|| view! {
                        <Button on_click=open_invite_modal disabled=ledger_busy>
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

            <Show when=move || revoke_outcome.get() == Some(true)>
                <p role="status" class="mb-4 text-sm">
                    {t_local("users.invites.revoked", "Revoked")}
                </p>
            </Show>
            <Show when=move || revoke_outcome.get() == Some(false)>
                <p role="alert" class="mb-4 rounded-xl bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                    {t_local("users.invites.revokeUnconfirmed", "Revocation was not confirmed. Check the refreshed list before trying again.")}
                </p>
            </Show>

            <Show when=move || access.can_list && is_current.get()>
                <form class="mb-3 flex flex-wrap items-center gap-3"
                    on:submit=move |event| {
                        event.prevent_default();
                        apply_filters(false);
                    }>
                    <label for="invite-email-search" class="text-sm font-medium">
                        {t_local("users.invites.searchLabel", "Invitee email")}
                    </label>
                    <DesignInput id="invite-email-search" value=search_draft set_value=set_search_draft
                        placeholder=t_local("users.invites.searchPlaceholder", "Email or part of it")
                        class="w-60" attr:maxlength="254" attr:autocomplete="off"
                        disabled=ledger_busy />
                    <label for="invite-issued-from" class="text-sm font-medium">
                        {t_local("users.invites.issuedFrom", "Issued from (UTC)")}
                    </label>
                    <DesignInput r#type="date" id="invite-issued-from" value=from_draft set_value=set_from_draft
                        class="w-40" invalid=Signal::derive(move || invalid_dates.get())
                        attr:min="0001-01-01" attr:max="9999-12-31"
                        disabled=ledger_busy />
                    <label for="invite-issued-through" class="text-sm font-medium">
                        {t_local("users.invites.issuedThrough", "Issued through (UTC)")}
                    </label>
                    <DesignInput r#type="date" id="invite-issued-through" value=through_draft set_value=set_through_draft
                        class="w-40" invalid=Signal::derive(move || invalid_dates.get())
                        attr:min="0001-01-01" attr:max="9999-12-31"
                        disabled=ledger_busy />
                    <DesignButton r#type="submit" variant=ButtonVariant::Outline
                        disabled=ledger_busy>
                        {t_local("users.invites.searchSubmit", "Search")}
                    </DesignButton>
                    <DesignButton r#type="button" variant=ButtonVariant::Ghost
                        disabled=Signal::derive(move || ledger_busy.get()
                            || (search_draft.with(String::is_empty) && from_draft.with(String::is_empty)
                                && through_draft.with(String::is_empty) && navigation.with(|nav| nav.filters.is_empty())
                                && !invalid_dates.get()))
                        on_click=Box::new(move || apply_filters(true))>
                        {t_local("users.invites.searchClear", "Clear search and dates")}
                    </DesignButton>
                </form>
                <Show when=move || invalid_dates.get()>
                    <p class="mb-3 text-sm text-destructive" role="alert">
                        {t_local("users.invites.invalidDates", "Enter valid dates with the start on or before the end.")}
                    </p>
                </Show>
                <div class="mb-3 flex flex-wrap items-center gap-3">
                    <label for="invite-status-filter" class="text-sm font-medium">
                        {t_local("users.invites.status", "Status")}
                    </label>
                    <Select id="invite-status-filter" options=filter_options
                        default_value="all" on_change=change_filter
                        disabled=ledger_busy />
                </div>
                <Suspense fallback=move || view! { <div class="h-10 animate-pulse rounded-lg bg-muted"></div> }>
                    {move || match invites_resource.get()
                        .filter(|(generation, _)| navigation.with(|nav| nav.generation == *generation))
                    {
                        None => view! { <div class="h-10 animate-pulse rounded-lg bg-muted"></div> }.into_any(),
                        Some((generation, Ok(page))) => {
                            let ready_to_navigate = !ledger_busy.get();
                            let still_current = move || is_current.get_untracked()
                                && !ledger_busy.get_untracked();
                            let (has_previous, filtered) = navigation.with(|nav| {
                                (!nav.cursors.is_empty(), nav.status.is_some() || !nav.filters.is_empty())
                            });
                            let pager = GridCursorPagination {
                                on_previous: (ready_to_navigate && has_previous).then(|| Callback::new(move |_| {
                                    if still_current() {
                                        navigation.update(|nav| {
                                            if nav.generation == generation && nav.cursors.pop().is_some() {
                                                nav.refresh();
                                            }
                                        });
                                    }
                                })),
                                on_next: page.next_after.filter(|after| ready_to_navigate && !navigation.with(|nav| nav.cursors.contains(after))).map(|after| Callback::new(move |_| {
                                    if still_current() {
                                        navigation.update(|nav| {
                                            if nav.generation == generation && !nav.cursors.contains(&after) {
                                                nav.cursors.push(after);
                                                nav.refresh();
                                            }
                                        });
                                    }
                                })),
                            };
                            let rows = StoredValue::new(page.items);
                            let cell = Callback::new(move |(invite, column): (UserInvite, String)| match column.as_str() {
                                "email" => view! { <span class="break-all">{invite.email}</span> }.into_any(),
                                "role" => view! { <Badge variant=BadgeVariant::Default>{invite.role}</Badge> }.into_any(),
                                "status" => {
                                    let (key, fallback) = ledger_status_label(invite.status);
                                    let variant = if invite.status == UserInviteStatus::Issued { BadgeVariant::Success } else { BadgeVariant::Default };
                                    view! { <Badge variant=variant>{t_local(key, fallback)}</Badge> }.into_any()
                                }
                                "dates" => view! {
                                    <dl class="space-y-1 text-xs">
                                        {invite_date_row(locale, t_local("users.invites.issued", "Issued"), invite.created_at)}
                                        {invite.consumed_at.map(|value| invite_date_row(locale, t_local("users.invites.used", "Used"), value))}
                                        {invite.revoked_at.map(|value| invite_date_row(locale, t_local("users.invites.revoked", "Revoked"), value))}
                                        {invite_date_row(locale, t_local("users.invites.expires", "Expires"), invite.expires_at)}
                                    </dl>
                                }.into_any(),
                                "actions" => {
                                    let revocable = access.can_manage && invite_is_revocable(&invite);
                                    revocable.then(|| view! {
                                        <DesignButton variant=ButtonVariant::Ghost size=Size::Xs
                                            class="text-destructive hover:underline"
                                            disabled=ledger_busy
                                            attr:aria-haspopup="dialog"
                                            on_click=Box::new(move || open_revoke_dialog.run((invite.clone(), generation)))>
                                            {t_local("users.invites.revoke", "Revoke")}
                                        </DesignButton>
                                    }).into_any()
                                }
                                _ => ().into_any(),
                            });
                            view! {
                                <DataGrid
                                    columns=columns.get_value()
                                    data=Signal::derive(move || rows.get_value())
                                    key_fn=|item: &UserInvite| item.id.clone()
                                    cell_renderer=cell
                                    cursor_pagination=pager
                                    allow_infinite_scroll=false
                                    empty_message=if filtered {
                                        t_local("users.invites.noMatches", "No invitations match these filters.")
                                    } else {
                                        t_local("users.invites.empty", "No invitations yet")
                                    }
                                    aria_label=t_local("users.invites.title", "Invitations")
                                />
                            }.into_any()
                        }
                        Some((_, Err(err))) => view! {
                            <p role="alert" class="rounded-xl bg-destructive/10 px-4 py-2 text-sm text-destructive">
                                {format!("{}: {}", t_local("users.invites.loadError", "Failed to load invitations"),
                                    locale.with_value(|locale| auth_transport_error_message(locale.as_deref(), &err)))}
                            </p>
                        }.into_any(),
                    }}
                </Suspense>
            </Show>

            <Dialog
                id="user-invite-revoke"
                open=Signal::derive(move || is_current.get() && revoke_open.get())
                on_open_change=Callback::new(move |next: bool| {
                    if !next {
                        close_revoke_dialog.run(());
                    }
                })
            >
                <DialogContent aria_describedby="user-invite-revoke-description">
                    <DialogHeader>
                        <DialogTitle>
                            {t_local("users.invites.revokeTitle", "Revoke invitation?")}
                        </DialogTitle>
                        <DialogDescription id="user-invite-revoke-description">
                            {move || revoke_draft.with(|draft| {
                                draft.as_ref().map(|(invite, _)| {
                                    locale.with_value(|locale| {
                                        invite_revoke_description(locale.as_deref(), &invite.email)
                                    })
                                })
                            })}
                        </DialogDescription>
                    </DialogHeader>
                    <DialogFooter>
                        <DesignButton variant=ButtonVariant::Outline
                            disabled=write_pending
                            on_click=Box::new(move || close_revoke_dialog.run(()))>
                            {t_local("users.invites.cancel", "Cancel")}
                        </DesignButton>
                        <DesignButton variant=ButtonVariant::Destructive
                            disabled=write_pending
                            on_click=Box::new(move || revoke_action.run(()))>
                            {move || if write_pending.get() {
                                t_local("users.invites.revoking", "Revoking…")
                            } else {
                                t_local("users.invites.revoke", "Revoke")
                            }}
                        </DesignButton>
                    </DialogFooter>
                </DialogContent>
            </Dialog>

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
                                        <FormField name="email" id="invite-email">
                                            <FormLabel>{t_local("users.invites.emailLabel", "Email")}</FormLabel>
                                            <FormInput value=invite_email on_input=move |value: String| set_invite_email.set(value) placeholder="teammate@example.com" input_type="email" autocomplete="off" omit_initial_value=true />
                                        </FormField>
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
