use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_current_user, use_tenant, use_token};
use rustok_grid::{ColumnFilters, GridColumnDef, GridPagination, RowSelection};
use rustok_grid_leptos::{DataGrid, GridCursorPagination};
use rustok_ui_core::{AdminQueryKey, UiRouteContext};
use rustok_ui_leptos::{Button, ButtonVariant, Input, Label, Select, SelectOption, Size, Textarea};

use crate::core::{
    RbacPermissionRowViewModel, build_rbac_admin_overview_view_model, build_rbac_permission_rows,
    build_role_assignment, build_role_update, filter_rbac_permission_rows, filter_rbac_roles,
    format_rbac_admin_bootstrap_error, parse_role_permission_text, rbac_permission_grid_columns,
    rbac_role_grid_columns, role_permissions_for_edit,
};
use crate::i18n::t;
use crate::model::{RbacMutationScope, RbacRoleCreation, RbacRoleDeletion, RbacRoleInfo};
use crate::transport;

fn loaded_resource<S, Fut, T>(
    source: impl Fn() -> S + Send + Sync + 'static,
    fetcher: impl Fn(S) -> Fut + Send + Sync + 'static,
) -> Resource<T>
where
    S: PartialEq + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = T> + Send + 'static,
    T: serde::Serialize + for<'de> serde::Deserialize<'de> + Send + Sync + 'static,
{
    Resource::new(source, fetcher)
}

#[component]
pub fn RbacAdmin() -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let current_user = use_current_user();
    let auth = use_auth();
    let client_scope = Signal::derive(move || auth.client_scope());
    let history_user_query =
        leptos_ui_routing::use_route_query_value(AdminQueryKey::HistoryUserId.as_str());
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let locale_source = locale.clone();
    let (refresh_epoch, set_refresh_epoch) = signal(0_u64);
    let (assignment_confirmed, set_assignment_confirmed) = signal(false);

    let bootstrap = loaded_resource(
        move || {
            (
                token.get(),
                tenant.get(),
                current_user.get(),
                locale_source.clone(),
                refresh_epoch.get(),
                client_scope.get(),
            )
        },
        move |(token, tenant, user, locale, _, _)| async move {
            transport::fetch_bootstrap(token, tenant, locale, user).await
        },
    );
    let on_mutated = Callback::new(move |_| {
        set_refresh_epoch.update(|epoch| *epoch = epoch.wrapping_add(1));
    });

    let on_assigned = Callback::new(move |_| {
        set_assignment_confirmed.set(true);
        on_mutated.run(());
    });
    let confirmation = StoredValue::new(t(
        locale.as_deref(),
        "rbac.roles.assignSuccess",
        "Role assigned.",
    ));
    let rbac_bootstrap = bootstrap;
    view! {
        <div class="space-y-6">
            <header class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-2">
                    <span class="inline-flex items-center rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground">
                        {t(locale.as_deref(), "rbac.badge", "rbac")}
                    </span>
                    <h1 class="text-2xl font-semibold text-card-foreground">
                        {t(locale.as_deref(), "rbac.title", "RBAC Runtime & Access Control")}
                    </h1>
                    <p class="max-w-3xl text-sm text-muted-foreground">
                        {t(locale.as_deref(), "rbac.subtitle", "Module-owned overview for live permission snapshot, role registry, and modular access catalog.")}
                    </p>
                </div>
            </header>

            <Show when=move || assignment_confirmed.get()>
                <p role="status" class="text-sm text-muted-foreground">{confirmation.get_value()}</p>
            </Show>

            <Suspense fallback=move || view! { <div class="h-32 animate-pulse rounded-2xl bg-muted"></div> }>
                {move || {
                    let loc = locale.clone();
                    rbac_bootstrap.get().map(move |result| match result {
                        Ok(data) => {
                            let mutation_scope = transport::mutation_scope_for_selected_path(
                                data.mutation_scope.clone(),
                            );
                            let can_manage_roles = mutation_scope.is_some()
                                && data.write_capabilities.manage_role_definitions;
                            let can_assign_role = mutation_scope.is_some()
                                && data.write_capabilities.assign_user_roles;
                            let show_read_only = mutation_scope.is_none()
                                && (data.write_capabilities.manage_role_definitions
                                    || data.write_capabilities.assign_user_roles);
                            let loc_str = loc.as_deref();
                            let read_only_message = t(loc_str, "rbac.roles.readOnlyScope",
                                "Role changes are unavailable in this view. Reload RBAC before editing.");
                            let reload_label = t(loc_str, "rbac.roles.reload", "Reload RBAC");
                            let view_model = build_rbac_admin_overview_view_model(loc_str, data.clone());
                            let granted_permissions = view_model.granted_permissions;
                            let permission_rows = RwSignal::new(build_rbac_permission_rows(&data.module_permissions, &data.roles));
                            let role_token = token.get();
                            let role_tenant = tenant.get();
                            let observed_client = client_scope.get();
                            let token_at_open = StoredValue::new(role_token.clone());
                            let tenant_at_open = StoredValue::new(role_tenant.clone());
                            let is_current = Signal::derive(move || {
                                client_scope.get() == observed_client
                                    && token.with(|value| token_at_open.with_value(|expected| value == expected))
                                    && tenant.with(|value| tenant_at_open.with_value(|expected| value == expected))
                            });
                            let initial_history_user = history_user_query.with(|query| {
                                query.as_deref().and_then(|value| crate::core::parse_history_uuid(value).ok().flatten())
                            });
                            let history_allowed = RwSignal::new(data.role_assignment_history_allowed);
                            let history = mutation_scope.clone().filter(|scope| {
                                observed_client.is_ready()
                                    && !data.tenant_slug.is_empty()
                                    && role_tenant.as_deref() == Some(data.tenant_slug.as_str())
                                    && scope.matches_browser_session(
                                        role_token.as_deref()
                                            .and_then(rustok_auth_ui::core::session_id_from_access_token)
                                            .and_then(|id| id.parse::<uuid::Uuid>().ok()),
                                    )
                            }).map(|scope| {
                                let role_token = role_token.clone();
                                let role_tenant = role_tenant.clone();
                                let loc = loc.clone();
                                view! {
                                    <Show when=move || history_allowed.get() && is_current.get()>
                                        <RoleAssignmentHistory scope=scope.clone() token=role_token.clone()
                                            tenant=role_tenant.clone() locale=loc.clone() is_current=is_current
                                            initial_user_id=initial_history_user />
                                    </Show>
                                }
                            });

                            view! {
                                <section class="grid gap-4 lg:grid-cols-3">
                                    {view_model
                                        .info_cards
                                        .into_iter()
                                        .map(|card| view! { <InfoCard label=card.label value=card.value /> })
                                        .collect_view()}
                                </section>

                                <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                                    <div class="flex items-center justify-between gap-4">
                                        <div>
                                            <h2 class="text-lg font-semibold text-card-foreground">
                                                {granted_permissions.title}
                                            </h2>
                                            <p class="text-sm text-muted-foreground">
                                                {granted_permissions.subtitle}
                                            </p>
                                        </div>
                                        <div class="text-sm text-muted-foreground">
                                            {granted_permissions.count_label}
                                        </div>
                                    </div>
                                    <div class="mt-4 flex flex-wrap gap-2">
                                        {granted_permissions
                                            .permissions
                                            .into_iter()
                                            .map(|permission| view! {
                                                <span class="rounded-full border border-border bg-background px-3 py-1 text-xs text-muted-foreground">
                                                    {permission}
                                                </span>
                                            })
                                            .collect_view()}
                                    </div>
                                </section>

                                {show_read_only.then(|| view! {
                                    <div class="flex items-center gap-3 rounded-md border p-3 text-sm" role="status">
                                        <p>{read_only_message}</p>
                                        <Button
                                            variant=ButtonVariant::Outline
                                            on_click=Box::new(move || on_mutated.run(()))
                                        >{reload_label}</Button>
                                    </div>
                                })}
                                <RbacRolesGridSection
                                    roles=data.roles
                                    locale=loc.clone()
                                    token=role_token
                                    tenant=role_tenant
                                    can_manage_roles=can_manage_roles
                                    can_assign_role=can_assign_role
                                    mutation_scope=mutation_scope
                                    tenant_slug=data.tenant_slug
                                    is_current=is_current
                                    permission_rows=permission_rows
                                    history_allowed=history_allowed
                                    on_assign_started=Callback::new(move |_| set_assignment_confirmed.set(false))
                                    on_assigned=on_assigned
                                    on_mutated=on_mutated
                                />

                                <RbacPermissionsGridSection rows=permission_rows locale=loc.clone() />
                                {history}
                            }
                            .into_any()
                        }
                        Err(err) => view! {
                            <div class="rounded-2xl border border-destructive/30 bg-destructive/10 px-5 py-4 text-sm text-destructive">
                                {format_rbac_admin_bootstrap_error(loc.as_deref(), err)}
                            </div>
                        }
                        .into_any(),
                    })
                }}
            </Suspense>
        </div>
    }
}

#[component]
fn InfoCard(label: String, value: String) -> impl IntoView {
    view! {
        <div class="rounded-2xl border border-border bg-card p-6 shadow-sm">
            <div class="text-sm text-muted-foreground">{label}</div>
            <div class="mt-2 text-lg font-semibold text-card-foreground break-all">{value}</div>
        </div>
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RoleCatalogStatus {
    Current,
    Reading,
    Stale,
}

#[component]
fn RbacRolesGridSection(
    roles: Vec<RbacRoleInfo>,
    locale: Option<String>,
    token: Option<String>,
    tenant: Option<String>,
    can_manage_roles: bool,
    can_assign_role: bool,
    mutation_scope: Option<RbacMutationScope>,
    tenant_slug: String,
    is_current: Signal<bool>,
    permission_rows: RwSignal<Vec<RbacPermissionRowViewModel>>,
    history_allowed: RwSignal<bool>,
    on_assign_started: Callback<()>,
    on_assigned: Callback<()>,
    on_mutated: Callback<()>,
) -> impl IntoView {
    let loc_str = locale.as_deref();
    let is_ru = loc_str
        .map(|locale| locale.starts_with("ru"))
        .unwrap_or(false);
    let mutation_scope = StoredValue::new(mutation_scope);
    let columns = rbac_role_grid_columns(loc_str, can_manage_roles || can_assign_role);

    let (search, set_search) = signal(String::new());
    let roles = RwSignal::new(roles);
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(
        1,
        10,
        roles.get_untracked().len() as u64,
    ));
    let filters = RwSignal::new(ColumnFilters::new());

    let (editor_open, set_editor_open) = signal(false);
    let (editing_role, set_editing_role) = signal(None::<RbacRoleInfo>);
    let (name, set_name) = signal(String::new());
    let (slug, set_slug) = signal(String::new());
    let (description, set_description) = signal(String::new());
    let (permissions_text, set_permissions_text) = signal(String::new());
    let (pending_delete, set_pending_delete) = signal(None::<RbacRoleDeletion>);
    let (saving, set_saving) = signal(false);
    let (assignment_open, set_assignment_open) = signal(false);
    let (assignment_role_id, set_assignment_role_id) = signal(String::new());
    let (assignment_user_id, set_assignment_user_id) = signal(String::new());
    let (error, set_error) = signal(None::<String>);
    let (draft_blocked, set_draft_blocked) = signal(false);
    let (recovery, set_recovery) = signal(RoleCatalogStatus::Current);
    let manage_allowed = RwSignal::new(can_manage_roles);
    let assign_allowed = RwSignal::new(can_assign_role);
    let current_user = use_current_user();
    let recovery_args =
        StoredValue::new((token.clone(), tenant.clone(), locale.clone(), tenant_slug));
    let refresh_roles = Callback::new(move |_| {
        if !is_current.get_untracked() || recovery.get_untracked() == RoleCatalogStatus::Reading {
            return;
        }
        let Some(scope) = mutation_scope.get_value() else {
            return;
        };
        let (token, tenant, locale, tenant_slug) = recovery_args.get_value();
        let user = current_user.get_untracked();
        set_recovery.set(RoleCatalogStatus::Reading);
        history_allowed.set(false);
        spawn_local(async move {
            let result = transport::refresh_role_catalog(token, tenant, locale, user).await;
            if is_current.try_get_untracked() != Some(true) {
                return;
            }
            match result {
                Ok(data) if data.matches_catalog_scope(&scope, &tenant_slug) => {
                    batch(|| {
                        permission_rows.set(build_rbac_permission_rows(
                            &data.module_permissions,
                            &data.roles,
                        ));
                        roles.set(data.roles);
                        manage_allowed.set(data.write_capabilities.manage_role_definitions);
                        assign_allowed.set(data.write_capabilities.assign_user_roles);
                        history_allowed.set(data.role_assignment_history_allowed);
                        set_recovery.set(RoleCatalogStatus::Current);
                    });
                }
                _ => set_recovery.set(RoleCatalogStatus::Stale),
            }
        });
    });
    let open_disabled = Signal::derive(move || {
        saving.get()
            || recovery.get() != RoleCatalogStatus::Current
            || draft_blocked.get()
            || !is_current.get()
    });
    let role_write_disabled = Signal::derive(move || open_disabled.get() || !manage_allowed.get());
    let recovery_reading = StoredValue::new(t(
        loc_str,
        "rbac.roles.recoveryReading",
        "Refreshing roles…",
    ));
    let recovery_failed = StoredValue::new(t(
        loc_str,
        "rbac.roles.recoveryFailed",
        "Could not refresh roles. Retry the read before opening a new form.",
    ));
    let reopen_draft = StoredValue::new(t(
        loc_str,
        "rbac.roles.reopenDraft",
        "This form cannot be submitted again. Close it and reopen from the refreshed role list.",
    ));

    let filtered_roles = Memo::new(move |_| {
        let query = search.get();
        let list = filter_rbac_roles(&roles.get(), &query);
        pagination.update(|state| state.total = list.len() as u64);
        list
    });

    let create_label = t(loc_str, "rbac.roles.create", "Create role");
    let edit_label = StoredValue::new(t(loc_str, "rbac.roles.edit", "Edit"));
    let save_label = StoredValue::new(t(loc_str, "rbac.roles.save", "Save role"));
    let cancel_label = StoredValue::new(t(loc_str, "rbac.roles.cancel", "Cancel"));
    let delete_label = StoredValue::new(t(loc_str, "rbac.roles.delete", "Delete"));
    let edit_title = StoredValue::new(t(loc_str, "rbac.roles.editTitle", "Edit role"));
    let roles_title = t(loc_str, "rbac.roles.title", "Roles");
    let name_label = StoredValue::new(t(loc_str, "rbac.roles.form.name", "Name"));
    let slug_label = StoredValue::new(t(loc_str, "rbac.roles.form.slug", "Slug"));
    let description_label =
        StoredValue::new(t(loc_str, "rbac.roles.form.description", "Description"));
    let permissions_label =
        StoredValue::new(t(loc_str, "rbac.roles.form.permissions", "Permissions"));
    let permissions_help = StoredValue::new(t(
        loc_str,
        "rbac.roles.form.permissionsHelp",
        "One permission per line; commas and semicolons are also accepted. Disabled modules never activate their grants.",
    ));
    let super_admin_help = StoredValue::new(t(
        loc_str,
        "rbac.roles.superAdminPermissions",
        "super_admin permissions are immutable.",
    ));
    let delete_help = StoredValue::new(t(
        loc_str,
        "rbac.roles.deleteHelp",
        "A role cannot be deleted while assigned to users. This operation cannot be undone.",
    ));
    let delete_confirm = StoredValue::new(t(loc_str, "rbac.roles.deleteConfirm", "Confirm delete"));
    let create_title = StoredValue::new(create_label.clone());

    let assign_label = StoredValue::new(t(loc_str, "rbac.roles.assign", "Assign role"));
    let assignment_hint = StoredValue::new(t(
        loc_str,
        "rbac.roles.assignHelp",
        "This replaces the user's roles for this tenant.",
    ));
    let assignment_user_label =
        StoredValue::new(t(loc_str, "rbac.roles.assignUserId", "User UUID"));
    let assignment_role_label = StoredValue::new(t(loc_str, "rbac.roles.assignRole", "Role"));
    let assignment_placeholder =
        StoredValue::new(t(loc_str, "rbac.roles.assignSelect", "Choose a role"));
    let assignment_invalid = StoredValue::new(t(
        loc_str,
        "rbac.roles.assignInvalid",
        "Enter a valid user UUID and select a persisted role.",
    ));
    let assignment_preview_loading = StoredValue::new(t(
        loc_str,
        "rbac.roles.assignLoading",
        "Checking available roles…",
    ));
    let assignment_preview_empty = StoredValue::new(t(
        loc_str,
        "rbac.roles.assignEmpty",
        "No roles can be assigned to this user.",
    ));
    let assignment_preview_unavailable = StoredValue::new(t(
        loc_str,
        "rbac.roles.assignUnavailable",
        "Could not check available roles.",
    ));
    let assignment_preview_retry = StoredValue::new(t(loc_str, "rbac.roles.assignRetry", "Retry"));
    let (assignment_default_role, set_assignment_default_role) = signal(String::new());
    let (preview_revision, set_preview_revision) = signal(0u32);
    let assignment_target = Memo::new(move |_| {
        let value = assignment_user_id.get();
        let trimmed = value.trim();
        assignment_open
            .get()
            .then(|| uuid::Uuid::parse_str(trimmed).ok())
            .flatten()
            .filter(|id| !id.is_nil() && id.to_string().eq_ignore_ascii_case(trimmed))
    });
    Effect::new(move |previous: Option<Option<uuid::Uuid>>| {
        let target = assignment_target.get();
        if previous.is_some_and(|previous| previous != target) {
            set_assignment_role_id.set(assignment_default_role.get_untracked());
            set_error.set(None);
        }
        target
    });
    let preview_token = token.clone();
    let preview_tenant = tenant.clone();
    let preview_locale = locale.clone();
    let preview = LocalResource::new(move || {
        let target = assignment_target.get();
        let revision = preview_revision.get();
        let scope = mutation_scope.get_value();
        let token = preview_token.clone();
        let tenant = preview_tenant.clone();
        let locale = preview_locale.clone();
        async move {
            match (target, scope) {
                (Some(user_id), Some(scope)) => Some((
                    user_id,
                    revision,
                    transport::fetch_assignable_roles(token, tenant, locale, scope, user_id)
                        .await
                        .map_err(|error| error.to_string()),
                )),
                _ => None,
            }
        }
    });
    let current_preview = Memo::new(move |_| {
        preview
            .get()
            .flatten()
            .and_then(|(target, revision, choices)| {
                (Some(target) == assignment_target.get() && revision == preview_revision.get())
                    .then_some(choices)
            })
    });
    let assignment_options = Signal::derive(move || {
        current_preview
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .map(|role| {
                SelectOption::new(
                    role.id.to_string(),
                    format!("{} ({})", role.display_name, role.slug),
                )
            })
            .collect::<Vec<_>>()
    });
    let effective_assignment_role = Signal::derive(move || {
        let selected_id = assignment_role_id.get();
        if assignment_options
            .with(|options| options.iter().any(|option| option.value == selected_id))
        {
            selected_id
        } else {
            String::new()
        }
    });
    let open_assignment = Callback::new(move |role_id: String| {
        if open_disabled.get_untracked() || !assign_allowed.get_untracked() {
            return;
        }
        set_pending_delete.set(None);
        set_editor_open.set(false);
        set_editing_role.set(None);
        set_assignment_user_id.set(String::new());
        set_assignment_default_role.set(role_id.clone());
        set_assignment_role_id.set(role_id);
        set_preview_revision.update(|revision| *revision = revision.wrapping_add(1));
        set_error.set(None);
        on_assign_started.run(());
        set_assignment_open.set(true);
    });
    let token_for_assignment = token.clone();
    let tenant_for_assignment = tenant.clone();
    let locale_for_assignment = locale.clone();
    let submit_assignment = Callback::new(move |_| {
        if open_disabled.get_untracked()
            || !assign_allowed.get_untracked()
            || !assignment_open.get_untracked()
        {
            return;
        }
        let Some(scope) = mutation_scope.get_value() else {
            return;
        };
        let intent = assignment_target.get_untracked().and_then(|user_id| {
            let choices = current_preview.get_untracked()?.ok()?;
            build_role_assignment(&choices, &assignment_role_id.get_untracked(), user_id)
        });
        let Some(intent) = intent else {
            set_error.set(Some(assignment_invalid.get_value()));
            return;
        };
        let token = token_for_assignment.clone();
        let tenant = tenant_for_assignment.clone();
        let locale = locale_for_assignment.clone();
        set_saving.set(true);
        set_error.set(None);
        spawn_local(async move {
            let result = transport::assign_user_role(token, tenant, locale, scope, intent).await;
            if set_saving.try_set(false).is_some() {
                return;
            }
            match result {
                Ok(()) => {
                    set_assignment_open.set(false);
                    on_assigned.run(());
                }
                Err(error) => {
                    set_error.set(Some(error.to_string()));
                    set_assignment_role_id.set(String::new());
                    set_preview_revision.update(|revision| *revision = revision.wrapping_add(1));
                }
            }
        });
    });

    let open_create = Callback::new(move |_| {
        if open_disabled.get_untracked() || !manage_allowed.get_untracked() {
            return;
        }
        set_draft_blocked.set(false);
        set_editing_role.set(None);
        set_assignment_open.set(false);
        set_name.set(String::new());
        set_slug.set(String::new());
        set_description.set(String::new());
        set_permissions_text.set(String::new());
        set_pending_delete.set(None);
        set_error.set(None);
        set_editor_open.set(true);
    });

    let open_edit = Callback::new(move |role: RbacRoleInfo| {
        if open_disabled.get_untracked() || !manage_allowed.get_untracked() || role.id.is_none() {
            return;
        }
        set_draft_blocked.set(false);
        set_assignment_open.set(false);
        set_name.set(role.display_name.clone());
        set_slug.set(role.slug.clone());
        set_description.set(role.description.clone().unwrap_or_default());
        set_permissions_text.set(role_permissions_for_edit(&role).join("\n"));
        set_editing_role.set(Some(role));
        set_pending_delete.set(None);
        set_error.set(None);
        set_editor_open.set(true);
    });

    let request_delete = Callback::new(move |target: RbacRoleDeletion| {
        if open_disabled.get_untracked() || !manage_allowed.get_untracked() {
            return;
        }
        set_draft_blocked.set(false);
        set_assignment_open.set(false);
        set_pending_delete.set(Some(target));
        set_error.set(None);
        set_editor_open.set(false);
    });

    let token_for_save = token.clone();
    let tenant_for_save = tenant.clone();
    let locale_for_save = locale.clone();
    let on_mutated_after_save = on_mutated;
    let save_role = Callback::new(move |_| {
        if role_write_disabled.get_untracked() || !editor_open.get_untracked() {
            return;
        }
        let Some(scope) = mutation_scope.get_value() else {
            return;
        };
        let editing = editing_role.get_untracked();
        let name_value = name.get_untracked().trim().to_string();
        let slug_value = slug.get_untracked().trim().to_lowercase();
        if name_value.is_empty() {
            set_error.set(Some(if is_ru {
                "Название роли не может быть пустым".to_string()
            } else {
                "Role name cannot be empty".to_string()
            }));
            return;
        }
        if editing.is_none() && slug_value.is_empty() {
            set_error.set(Some(if is_ru {
                "Укажите slug роли".to_string()
            } else {
                "Role slug is required".to_string()
            }));
            return;
        }

        let description_value = description.get_untracked().trim().to_string();
        let description_value = (!description_value.is_empty()).then_some(description_value);
        let permission_values = parse_role_permission_text(&permissions_text.get_untracked());
        let update = match &editing {
            Some(role) => {
                let Some(update) = build_role_update(
                    role,
                    &name_value,
                    description_value.as_deref(),
                    &permission_values,
                ) else {
                    return;
                };
                if !update.has_changes() {
                    set_editor_open.set(false);
                    set_editing_role.set(None);
                    set_error.set(None);
                    return;
                }
                Some(update)
            }
            None => None,
        };

        let token = token_for_save.clone();
        let tenant = tenant_for_save.clone();
        let locale = locale_for_save.clone();
        set_saving.set(true);
        set_error.set(None);
        let on_mutated = on_mutated_after_save;

        spawn_local(async move {
            let result = match update {
                Some(update) => transport::update_role(token, tenant, locale, scope, update).await,
                None => {
                    transport::create_role(
                        token,
                        tenant,
                        locale,
                        scope,
                        RbacRoleCreation {
                            name: name_value,
                            slug: slug_value,
                            description: description_value,
                            permissions: permission_values,
                        },
                    )
                    .await
                }
            };

            if set_saving.try_set(false).is_some() {
                return;
            }
            match result {
                Ok(updated_role) => {
                    roles.update(|items| {
                        if let Some(existing) = items
                            .iter_mut()
                            .find(|item| item.id.is_some() && item.id == updated_role.id)
                        {
                            *existing = updated_role.clone();
                        } else {
                            items.push(updated_role.clone());
                        }
                        items.sort_by(|left, right| left.slug.cmp(&right.slug));
                    });
                    set_editor_open.set(false);
                    set_editing_role.set(None);
                    set_error.set(None);
                    on_mutated.run(());
                }
                Err(transport_error) => {
                    set_error.set(Some(transport_error.to_string()));
                    set_draft_blocked.set(true);
                    refresh_roles.run(());
                }
            }
        });
    });

    let token_for_delete = token.clone();
    let tenant_for_delete = tenant.clone();
    let locale_for_delete = locale.clone();
    let on_mutated_after_delete = on_mutated;
    let confirm_delete = Callback::new(move |_| {
        if role_write_disabled.get_untracked() {
            return;
        }
        let Some(scope) = mutation_scope.get_value() else {
            return;
        };
        let Some(target) = pending_delete.get_untracked() else {
            return;
        };
        let token = token_for_delete.clone();
        let tenant = tenant_for_delete.clone();
        let locale = locale_for_delete.clone();
        set_saving.set(true);
        set_error.set(None);
        let on_mutated = on_mutated_after_delete;

        spawn_local(async move {
            let result = transport::delete_role(token, tenant, locale, scope, target.clone()).await;
            if set_saving.try_set(false).is_some() {
                return;
            }
            match result {
                Ok(()) => {
                    roles.update(|items| {
                        items.retain(|role| {
                            role.id.as_deref() != Some(target.target.role_id.as_str())
                        })
                    });
                    set_pending_delete.set(None);
                    set_error.set(None);
                    on_mutated.run(());
                }
                Err(transport_error) => {
                    set_error.set(Some(transport_error.to_string()));
                    set_draft_blocked.set(true);
                    refresh_roles.run(());
                }
            }
        });
    });

    let editor_disabled = Signal::derive(move || saving.get());
    let cell_renderer = Callback::new(move |(item, col_id): (RbacRoleInfo, String)| {
        match col_id.as_str() {
            "name" => view! {
                <span class="font-medium text-card-foreground">{item.display_name}</span>
            }
            .into_any(),
            "slug" => view! {
                <span class="font-mono text-xs text-muted-foreground">{item.slug}</span>
            }
            .into_any(),
            "type" => {
                let is_system = item.is_system;
                view! {
                    <span class=if is_system {
                        "inline-flex items-center px-2 py-0.5 rounded text-xs font-medium bg-amber-500/10 text-amber-600 border border-amber-500/20"
                    } else {
                        "inline-flex items-center px-2 py-0.5 rounded text-xs font-medium bg-sky-500/10 text-sky-600 border border-sky-500/20"
                    }>
                        {if is_system {
                            if is_ru { "Системная" } else { "System" }
                        } else {
                            if is_ru { "Пользовательская" } else { "Custom" }
                        }}
                    </span>
                }
                .into_any()
            }
            "permissions_count" => {
                let count = item.permissions.len();
                let inactive = item.inactive_permissions.len();
                view! {
                    <span class="inline-flex items-center px-2 py-0.5 rounded text-xs font-medium bg-muted text-foreground">
                        {count}
                        {if inactive > 0 { format!(" ({} {})", inactive, if is_ru { "неактивных" } else { "inactive" }) } else { String::new() }}
                    </span>
                }
                .into_any()
            }
            "preview" => {
                let perms = role_permissions_for_edit(&item);
                let inactive = item.inactive_permissions;
                view! {
                    <div class="flex flex-wrap gap-1 max-h-16 overflow-y-auto py-1">
                        {perms.into_iter().map(|permission| {
                            let dormant = inactive.contains(&permission);
                            let label = if dormant { format!("{} ({})", permission, if is_ru { "неактивно" } else { "inactive" }) } else { permission };
                            view! {
                                <span class="rounded border border-border bg-background px-1.5 py-0.5 text-[10px] font-mono text-muted-foreground">
                                    {label}
                                </span>
                            }
                        }).collect_view()}
                    </div>
                }
                .into_any()
            }
            "actions" => {
                let role_for_edit = item.clone();
                let missing_role_id = item.id.is_none();
                let assignment_target = item.id.clone().filter(|_| can_assign_role);
                let delete_target = can_manage_roles
                    .then(|| RbacRoleDeletion::from_role(item))
                    .flatten();
                let edit_callback = open_edit;
                let delete_callback = request_delete;
                view! {
                    <div class="flex items-center justify-center gap-2">
                        {can_manage_roles.then(|| view! {
                            <Button
                                variant=ButtonVariant::Outline
                                size=Size::Sm
                                disabled=Signal::derive(move || missing_role_id || open_disabled.get() || !manage_allowed.get())
                                on_click=Box::new(move || edit_callback.run(role_for_edit.clone()))
                            >
                                {edit_label.get_value()}
                            </Button>
                        })}
                        {assignment_target.map(|id| view! {
                            <Button
                                variant=ButtonVariant::Outline
                                size=Size::Sm
                                disabled=Signal::derive(move || open_disabled.get() || !assign_allowed.get())
                                on_click=Box::new(move || open_assignment.run(id.clone()))
                            >
                                {assign_label.get_value()}
                            </Button>
                        })}
                        {delete_target.map(|target| view! {
                            <Button
                                variant=ButtonVariant::Destructive
                                size=Size::Sm
                                disabled=Signal::derive(move || open_disabled.get() || !manage_allowed.get())
                                on_click=Box::new(move || delete_callback.run(target.clone()))
                            >
                                {delete_label.get_value()}
                            </Button>
                        })}
                    </div>
                }
                .into_any()
            }
            _ => ().into_any(),
        }
    });

    let empty_msg = if is_ru {
        "Роли не найдены".to_string()
    } else {
        "No roles found".to_string()
    };
    let slug_disabled = Signal::derive(move || saving.get() || editing_role.get().is_some());
    let permissions_disabled = Signal::derive(move || {
        saving.get()
            || editing_role
                .get()
                .is_some_and(|role| role.slug == "super_admin")
    });

    view! {
        <section class="rounded-2xl border border-border bg-card p-6 shadow-sm space-y-4">
            <div class="flex flex-col sm:flex-row sm:items-center justify-between gap-4">
                <div>
                    <h2 class="text-lg font-semibold text-card-foreground">{roles_title}</h2>
                    <p class="text-sm text-muted-foreground">
                        {if is_ru { "Встроенные роли платформы и связанные разрешения" } else { "Platform roles and associated permission scopes" }}
                    </p>
                </div>
                <div class="flex flex-col sm:flex-row items-stretch sm:items-center gap-2">
                    <Input
                        value=search
                        set_value=set_search
                        placeholder=if is_ru { "Поиск ролей..." } else { "Search roles..." }
                        class="w-full sm:w-64"
                    />
                    {can_assign_role.then(|| view! {
                        <Button
                            variant=ButtonVariant::Outline
                            disabled=Signal::derive(move || open_disabled.get() || !assign_allowed.get())
                            on_click=Box::new(move || open_assignment.run(String::new()))
                        >
                            {assign_label.get_value()}
                        </Button>
                    })}
                    {can_manage_roles.then(|| view! {
                        <Button disabled=Signal::derive(move || open_disabled.get() || !manage_allowed.get()) on_click=Box::new(move || open_create.run(()))>
                            {create_label.clone()}
                        </Button>
                    })}
                </div>
            </div>

            {move || match recovery.get() {
                RoleCatalogStatus::Reading => view! { <p role="status">{recovery_reading.get_value()}</p> }.into_any(),
                RoleCatalogStatus::Stale => view! { <div class="flex items-center gap-2">
                    <p role="alert">{recovery_failed.get_value()}</p>
                    <Button variant=ButtonVariant::Outline on_click=Box::new(move || refresh_roles.run(()))>
                        {assignment_preview_retry.get_value()}
                    </Button>
                </div> }.into_any(),
                RoleCatalogStatus::Current => ().into_any(),
            }}
            <Show when=move || assignment_open.get()>
                <form
                    class="rounded-xl border border-border bg-background p-4 space-y-4"
                    on:submit=move |event| {
                        event.prevent_default();
                        submit_assignment.run(());
                    }
                >
                    <h3 class="text-base font-semibold">{assign_label.get_value()}</h3>
                    <p class="text-sm text-muted-foreground">{assignment_hint.get_value()}</p>
                    <div class="grid gap-4 md:grid-cols-2">
                        <div class="space-y-2">
                            <Label r#for="rbac-assignment-user">{assignment_user_label.get_value()}</Label>
                            <Input id="rbac-assignment-user" value=assignment_user_id set_value=set_assignment_user_id required=true disabled=editor_disabled />
                        </div>
                        <div class="space-y-2">
                            <Label r#for="rbac-assignment-role">{assignment_role_label.get_value()}</Label>
                            <Select id="rbac-assignment-role" options=assignment_options
                                placeholder=assignment_placeholder.get_value() value=assignment_role_id
                                set_value=set_assignment_role_id required=true
                                disabled=Signal::derive(move || saving.get() || assignment_options.get().is_empty()) />
                        </div>
                    </div>
                    {move || {
                        if assignment_target.get().is_none() {
                            return ().into_any();
                        }
                        match current_preview.get() {
                            None => view! { <p role="status" class="text-sm text-muted-foreground">
                                {assignment_preview_loading.get_value()}
                            </p> }.into_any(),
                            Some(Ok(roles)) if roles.is_empty() => view! { <p role="status" class="text-sm text-muted-foreground">
                                {assignment_preview_empty.get_value()}
                            </p> }.into_any(),
                            Some(Err(_)) => view! { <div class="flex items-center gap-2">
                                <p role="alert" class="text-sm text-destructive">
                                    {assignment_preview_unavailable.get_value()}
                                </p>
                                <button type="button" class="text-sm underline" on:click=move |_| {
                                    set_preview_revision.update(|revision| *revision = revision.wrapping_add(1));
                                }>
                                    {assignment_preview_retry.get_value()}
                                </button>
                            </div> }.into_any(),
                            Some(Ok(_)) => ().into_any(),
                        }
                    }}
                    <Show when=move || error.get().is_some()>
                        <p role="alert" class="text-sm text-destructive">{move || error.get().unwrap_or_default()}</p>
                    </Show>
                    <div class="flex items-center gap-2">
                        <Button
                            r#type="submit"
                            disabled=Signal::derive(move || saving.get() || effective_assignment_role.get().is_empty())
                            loading=Signal::derive(move || saving.get())
                        >{assign_label.get_value()}</Button>
                        <Button
                            variant=ButtonVariant::Outline
                            disabled=editor_disabled
                            on_click=Box::new(move || {
                                if !saving.get_untracked() {
                                    set_assignment_open.set(false);
                                    set_error.set(None);
                                }
                            })
                        >{cancel_label.get_value()}</Button>
                    </div>
                </form>
            </Show>

            <Show when=move || editor_open.get()>
                <div class="rounded-xl border border-border bg-background p-4 space-y-4">
                    <div>
                        <h3 class="text-base font-semibold text-card-foreground">
                            {move || if editing_role.get().is_some() { edit_title.get_value() } else { create_title.get_value() }}
                        </h3>
                        <p class="text-sm text-muted-foreground">
                            {if is_ru { "Изменения проверяются RBAC owner в актуальной транзакции." } else { "Changes are validated by the RBAC owner inside the current authority transaction." }}
                        </p>
                    </div>
                    <div class="grid gap-4 md:grid-cols-2">
                        <div class="space-y-2">
                            <Label r#for="rbac-role-name">{name_label.get_value()}</Label>
                            <Input
                                id="rbac-role-name"
                                value=name
                                set_value=set_name
                                required=true
                                disabled=editor_disabled
                                placeholder=if is_ru { "Название роли" } else { "Role name" }
                            />
                        </div>
                        <div class="space-y-2">
                            <Label r#for="rbac-role-slug">{slug_label.get_value()}</Label>
                            <Input
                                id="rbac-role-slug"
                                value=slug
                                set_value=set_slug
                                required=true
                                disabled=slug_disabled
                                placeholder="support"
                            />
                        </div>
                        <div class="space-y-2 md:col-span-2">
                            <Label r#for="rbac-role-description">{description_label.get_value()}</Label>
                            <Textarea
                                id="rbac-role-description"
                                value=description
                                set_value=set_description
                                rows=3
                                disabled=editor_disabled
                                placeholder=if is_ru { "Назначение роли" } else { "Role purpose" }
                            />
                        </div>
                        <div class="space-y-2 md:col-span-2">
                            <Label r#for="rbac-role-permissions">{permissions_label.get_value()}</Label>
                            <Textarea
                                id="rbac-role-permissions"
                                value=permissions_text
                                set_value=set_permissions_text
                                rows=8
                                disabled=permissions_disabled
                                class="font-mono"
                                placeholder="users:read\nproducts:read"
                            />
                            <p class="text-xs text-muted-foreground">{permissions_help.get_value()}</p>
                            <Show when=move || editing_role.get().is_some_and(|role| role.slug == "super_admin")>
                                <p class="text-xs text-muted-foreground">{super_admin_help.get_value()}</p>
                            </Show>
                        </div>
                    </div>
                    <Show when=move || draft_blocked.get()>
                        <p role="status" class="text-sm text-muted-foreground">{reopen_draft.get_value()}</p>
                    </Show>
                    <Show when=move || error.get().is_some()>
                        <div class="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive">
                            {move || error.get().unwrap_or_default()}
                        </div>
                    </Show>
                    <div class="flex items-center gap-2">
                        <Button
                            disabled=role_write_disabled
                            loading=Signal::derive(move || saving.get())
                            on_click=Box::new(move || save_role.run(()))
                        >
                            {save_label.get_value()}
                        </Button>
                        <Button
                            variant=ButtonVariant::Outline
                            disabled=editor_disabled
                            on_click=Box::new(move || {
                                set_editor_open.set(false);
                                set_editing_role.set(None);
                                set_draft_blocked.set(false);
                                set_error.set(None);
                            })
                        >
                            {cancel_label.get_value()}
                        </Button>
                    </div>
                </div>
            </Show>

            <Show when=move || pending_delete.get().is_some()>
                <div class="rounded-xl border border-destructive/30 bg-destructive/5 p-4 space-y-3" role="alertdialog" aria-live="assertive">
                    <p class="text-sm font-medium text-card-foreground">
                        {move || pending_delete.get().map(|target| {
                            let slug = target.target.slug;
                            if is_ru { format!("Удалить роль «{slug}»?") } else { format!("Delete role “{slug}”?") }
                        }).unwrap_or_default()}
                    </p>
                    <p class="text-xs text-muted-foreground">{delete_help.get_value()}</p>
                    <Show when=move || draft_blocked.get()>
                        <p role="status" class="text-sm text-muted-foreground">{reopen_draft.get_value()}</p>
                    </Show>
                    <Show when=move || error.get().is_some()>
                        <div class="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive">
                            {move || error.get().unwrap_or_default()}
                        </div>
                    </Show>
                    <div class="flex items-center gap-2">
                        <Button
                            variant=ButtonVariant::Destructive
                            disabled=role_write_disabled
                            loading=Signal::derive(move || saving.get())
                            on_click=Box::new(move || confirm_delete.run(()))
                        >
                            {delete_confirm.get_value()}
                        </Button>
                        <Button
                            variant=ButtonVariant::Outline
                            disabled=Signal::derive(move || saving.get())
                            on_click=Box::new(move || {
                                set_pending_delete.set(None);
                                set_draft_blocked.set(false);
                                set_error.set(None);
                            })
                        >
                            {cancel_label.get_value()}
                        </Button>
                    </div>
                </div>
            </Show>

            <DataGrid
                aria_label=t(loc_str, "rbac.roles.table", "Roles")
                columns=columns
                data=filtered_roles.into()
                key_fn=|item: &RbacRoleInfo| item.slug.clone()
                cell_renderer=cell_renderer
                empty_message=empty_msg
                selection=selection
                pagination=pagination
                filters=filters
            />
        </section>
    }
}

#[component]
fn RbacPermissionsGridSection(
    rows: RwSignal<Vec<RbacPermissionRowViewModel>>,
    locale: Option<String>,
) -> impl IntoView {
    let loc_str = locale.as_deref();
    let is_ru = loc_str
        .map(|locale| locale.starts_with("ru"))
        .unwrap_or(false);
    let columns = rbac_permission_grid_columns(loc_str);

    let (search, set_search) = signal(String::new());
    let (selected_module, set_selected_module) = signal(String::from("all"));
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(
        1,
        25,
        rows.with_untracked(|rows| rows.len() as u64),
    ));
    let filters = RwSignal::new(ColumnFilters::new());

    let module_options = Signal::derive(move || {
        let mut options = vec![SelectOption::new(
            "all",
            if is_ru {
                "Все модули"
            } else {
                "All modules"
            },
        )];
        let available_modules = rows.with(|rows| {
            rows.iter()
                .map(|row| row.module_slug.clone())
                .collect::<std::collections::BTreeSet<_>>()
        });
        options.extend(
            available_modules
                .into_iter()
                .map(|module| SelectOption::new(module.clone(), module)),
        );
        options
    });

    let filtered_rows = Memo::new(move |_| {
        let query = search.get();
        let module = selected_module.get();
        let list = rows.with(|all| filter_rbac_permission_rows(all, &query, Some(module.as_str())));
        pagination.update(|state| state.total = list.len() as u64);
        list
    });

    let cell_renderer = Callback::new(
        move |(item, col_id): (RbacPermissionRowViewModel, String)| {
            match col_id.as_str() {
                "module" => view! {
                    <span class="inline-flex items-center px-2 py-0.5 rounded text-xs font-mono font-medium border border-border bg-muted/40 text-foreground">
                        {item.module_slug}
                    </span>
                }
                .into_any(),
                "permission" => view! {
                    <span class="font-mono text-xs font-semibold text-foreground">
                        {item.permission}
                        {if item.inactive { if is_ru { " (неактивно)" } else { " (inactive)" } } else { "" }}
                    </span>
                }
                .into_any(),
                "roles" => {
                    let role_names = item.roles;
                    view! {
                        <div class="flex flex-wrap gap-1">
                            {role_names
                                .into_iter()
                                .map(|role| view! {
                                    <span class="rounded border border-border bg-background px-2 py-0.5 text-xs text-muted-foreground">
                                        {role}
                                    </span>
                                })
                                .collect_view()}
                        </div>
                    }
                    .into_any()
                }
                _ => ().into_any(),
            }
        },
    );

    let empty_msg = if is_ru {
        "Разрешения не найдены".to_string()
    } else {
        "No permissions found".to_string()
    };
    let permissions_title = t(loc_str, "rbac.permissions.title", "Permissions Catalog");

    view! {
        <section class="rounded-2xl border border-border bg-card p-6 shadow-sm space-y-4">
            <div class="flex flex-col sm:flex-row sm:items-center justify-between gap-4">
                <div>
                    <h2 class="text-lg font-semibold text-card-foreground">{permissions_title}</h2>
                    <p class="text-sm text-muted-foreground">
                        {if is_ru { "Все разрешения платформы, сгруппированные по модулям" } else { "All platform permissions indexed by module ownership" }}
                    </p>
                </div>
                <div class="flex flex-col sm:flex-row items-stretch sm:items-center gap-2">
                    <Select
                        options=module_options
                        value=selected_module
                        set_value=set_selected_module
                    />
                    <Input
                        value=search
                        set_value=set_search
                        placeholder=if is_ru { "Поиск прав..." } else { "Search permissions..." }
                        class="w-full sm:w-64"
                    />
                </div>
            </div>

            <DataGrid
                aria_label=t(loc_str, "rbac.permissions.table", "Permissions")
                columns=columns
                data=filtered_rows.into()
                key_fn=|item: &RbacPermissionRowViewModel| item.permission.clone()
                cell_renderer=cell_renderer
                empty_message=empty_msg
                selection=selection
                pagination=pagination
                filters=filters
            />
        </section>
    }
}

#[derive(Default)]
struct RoleHistoryNavigation {
    revision: u64,
    filters: crate::model::RoleAssignmentHistoryFilters,
    cursors: Vec<String>,
}

impl RoleHistoryNavigation {
    fn restart(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.cursors.clear();
    }
}

#[component]
fn RoleAssignmentHistory(
    scope: RbacMutationScope,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
    is_current: Signal<bool>,
    initial_user_id: Option<uuid::Uuid>,
) -> impl IntoView {
    use crate::core::InvalidHistoryFilters;
    use crate::model::RoleAssignmentHistoryEntry;
    let request = StoredValue::new((scope, token, tenant, locale.clone()));
    let loc = StoredValue::new(locale);
    let label =
        move |key: &str, fallback: &str| loc.with_value(|loc| t(loc.as_deref(), key, fallback));
    let navigation = RwSignal::new(RoleHistoryNavigation {
        filters: crate::model::RoleAssignmentHistoryFilters {
            user_id: initial_user_id,
            ..Default::default()
        },
        ..Default::default()
    });
    let (user_draft, set_user_draft) =
        signal(initial_user_id.map(|id| id.to_string()).unwrap_or_default());
    let (actor_draft, set_actor_draft) = signal(String::new());
    let (from_draft, set_from_draft) = signal(String::new());
    let (through_draft, set_through_draft) = signal(String::new());
    let filter_error = RwSignal::new(None::<InvalidHistoryFilters>);
    let open = RwSignal::new(initial_user_id.is_some());
    let data = loaded_resource(
        move || {
            navigation.with(|nav| {
                (
                    nav.revision,
                    nav.cursors.last().cloned(),
                    nav.filters,
                    open.get() && is_current.get(),
                )
            })
        },
        move |(revision, after, filters, admitted)| {
            let request = admitted.then(|| request.get_value());
            async move {
                let expected_after = after.clone();
                let page = match request {
                    Some((scope, token, tenant, locale)) => {
                        transport::fetch_role_assignment_history(
                            token, tenant, locale, scope, filters, after,
                        )
                        .await
                        .map_err(|error| error.to_string())
                        .and_then(|page| {
                            if page.matches_request(filters, expected_after.as_deref()) {
                                Ok(Some(page))
                            } else {
                                Err("Invalid RBAC role history response".into())
                            }
                        })
                    }
                    None => Ok(None),
                };
                (revision, page)
            }
        },
    );
    let columns = StoredValue::new(vec![
        GridColumnDef::new("time", label("rbac.history.time", "Time (UTC)")).width(235),
        GridColumnDef::new("actor", label("rbac.history.actor", "Changed by")).width(290),
        GridColumnDef::new("user", label("rbac.history.user", "User")).width(290),
        GridColumnDef::new("before", label("rbac.history.before", "Previous roles")).width(245),
        GridColumnDef::new("after", label("rbac.history.after", "Assigned role")).width(225),
    ]);
    let reset = move || navigation.update(RoleHistoryNavigation::restart);
    let apply_filters = move |clear: bool| {
        if !is_current.get_untracked() {
            return;
        }
        let parsed = if clear {
            Ok(crate::model::RoleAssignmentHistoryFilters::default())
        } else {
            crate::core::parse_history_filters(
                &user_draft.get_untracked(),
                &actor_draft.get_untracked(),
                &from_draft.get_untracked(),
                &through_draft.get_untracked(),
            )
        };
        let filters = match parsed {
            Ok(filters) => filters,
            Err(error) => {
                filter_error.set(Some(error));
                return;
            }
        };
        filter_error.set(None);
        set_user_draft.set(filters.user_id.map(|id| id.to_string()).unwrap_or_default());
        set_actor_draft.set(
            filters
                .actor_id
                .map(|id| id.to_string())
                .unwrap_or_default(),
        );
        set_from_draft.set(
            filters
                .occurred_from
                .map(|date| date.to_string())
                .unwrap_or_default(),
        );
        set_through_draft.set(
            filters
                .occurred_through
                .map(|date| date.to_string())
                .unwrap_or_default(),
        );
        navigation.update(|nav| {
            if nav.filters != filters {
                nav.filters = filters;
                nav.restart();
            }
        });
    };
    view! {
        <Show when=move || is_current.get()>
            <section class="space-y-4 rounded-2xl border border-border bg-card p-6">
                <div class="flex flex-wrap items-center justify-between gap-3">
                    <h2 class="text-lg font-semibold">{label("rbac.history.title", "Role assignment history")}</h2>
                    <Button variant=ButtonVariant::Outline on_click=Box::new(move || {
                        if is_current.get_untracked() {
                            reset();
                            open.set(true);
                        }
                    })>
                        {move || if open.get() { label("rbac.history.refresh", "Refresh") }
                        else { label("rbac.history.open", "View history") }}
                    </Button>
                </div>
                <Show when=move || open.get()>
                    <form class="flex flex-wrap items-end gap-3" on:submit=move |event| {
                        event.prevent_default();
                        apply_filters(false);
                    }>
                        <div class="space-y-1">
                            <Label r#for="rbac-history-user-filter">{label("rbac.history.userFilter", "User UUID")}</Label>
                            <Input id="rbac-history-user-filter" value=user_draft set_value=set_user_draft
                                class="w-80 max-w-full" attr:autocomplete="off" attr:maxlength="64"
                                invalid=Signal::derive(move || filter_error.get() == Some(InvalidHistoryFilters::User)) />
                        </div>
                        <div class="space-y-1">
                            <Label r#for="rbac-history-actor-filter">{label("rbac.history.actorFilter", "Changed by (UUID)")}</Label>
                            <Input id="rbac-history-actor-filter" value=actor_draft set_value=set_actor_draft
                                class="w-80 max-w-full" attr:autocomplete="off" attr:maxlength="64"
                                invalid=Signal::derive(move || filter_error.get() == Some(InvalidHistoryFilters::Actor)) />
                        </div>
                        <div class="space-y-1">
                            <Label r#for="rbac-history-from">{label("rbac.history.occurredFrom", "From (UTC)")}</Label>
                            <Input id="rbac-history-from" r#type="date" class="w-40" value=from_draft set_value=set_from_draft
                                attr:min="0001-01-01" attr:max="9999-12-31"
                                invalid=Signal::derive(move || filter_error.get() == Some(InvalidHistoryFilters::Dates)) />
                        </div>
                        <div class="space-y-1">
                            <Label r#for="rbac-history-through">{label("rbac.history.occurredThrough", "Through (UTC)")}</Label>
                            <Input id="rbac-history-through" r#type="date" class="w-40" value=through_draft set_value=set_through_draft
                                attr:min="0001-01-01" attr:max="9999-12-31"
                                invalid=Signal::derive(move || filter_error.get() == Some(InvalidHistoryFilters::Dates)) />
                        </div>
                        <Button r#type="submit" variant=ButtonVariant::Outline>{label("rbac.history.applyFilters", "Filter")}</Button>
                        <Button r#type="button" variant=ButtonVariant::Ghost
                            disabled=Signal::derive(move || user_draft.with(String::is_empty)
                                && actor_draft.with(String::is_empty) && from_draft.with(String::is_empty) && through_draft.with(String::is_empty)
                                && navigation.with(|nav| nav.filters.is_empty()) && filter_error.get().is_none())
                            on_click=Box::new(move || apply_filters(true))>
                            {label("rbac.history.clearFilters", "Clear filters")}
                        </Button>
                    </form>
                    {move || filter_error.get().map(|error| view! {
                        <p role="alert" class="text-destructive">
                            {match error {
                                InvalidHistoryFilters::User => label("rbac.history.invalidUser", "Enter a valid user UUID. The current filters have not changed."),
                                InvalidHistoryFilters::Actor => label("rbac.history.invalidActor", "Enter a valid actor UUID. The current filters have not changed."),
                                InvalidHistoryFilters::Dates => label("rbac.history.invalidDates", "Enter valid dates with the start on or before the end."),
                            }}
                        </p>
                    })}
                    <Suspense fallback=move || view! { <p role="status">{label("rbac.history.loading", "Loading history…")}</p> }>
                        {move || {
                            let (generation, filtered) = navigation.with(|nav| (nav.revision, !nav.filters.is_empty()));
                            match data.get().filter(|(revision, _)| *revision == generation && is_current.get()) {
                                Some((_, Ok(Some(page)))) => {
                                    let has_previous = navigation.with(|nav| !nav.cursors.is_empty());
                                    let pager = GridCursorPagination {
                                        on_previous: has_previous.then(|| Callback::new(move |_| {
                                            if is_current.get_untracked() {
                                                navigation.update(|nav| {
                                                    if nav.revision == generation && nav.cursors.pop().is_some() {
                                                        nav.revision = nav.revision.wrapping_add(1);
                                                    }
                                                });
                                            }
                                        })),
                                        on_next: page.next_after.map(|after| Callback::new(move |_| {
                                            if is_current.get_untracked() {
                                                navigation.update(|nav| {
                                                    if nav.revision == generation && !nav.cursors.contains(&after) {
                                                        nav.cursors.push(after.clone());
                                                        nav.revision = nav.revision.wrapping_add(1);
                                                    }
                                                });
                                            }
                                        })),
                                    };
                                    let rows = StoredValue::new(page.items);
                                    let cells = Callback::new(move |(row, column): (RoleAssignmentHistoryEntry, String)| {
                                        match column.as_str() {
                                            "time" => {
                                                let datetime = row.occurred_at.clone();
                                                view! { <time datetime=datetime>{row.occurred_at}</time> }.into_any()
                                            },
                                            "actor" => view! { <code>{row.actor_id.to_string()}</code> }.into_any(),
                                            "user" => view! { <code>{row.user_id.to_string()}</code> }.into_any(),
                                            "before" if row.previous_roles.is_empty() => "—".into_any(),
                                            "before" => view! { <ul>{row.previous_roles.into_iter().map(|role| view! {
                                                <li><code title=role.id.to_string()>{role.slug}</code></li>
                                            }).collect_view()}</ul> }.into_any(),
                                            "after" => view! { <code title=row.assigned_role.id.to_string()>{row.assigned_role.slug}</code> }.into_any(),
                                            _ => ().into_any(),
                                        }
                                    });
                                    view! {
                                        <DataGrid columns=columns.get_value()
                                            data=Signal::derive(move || rows.get_value())
                                            key_fn=|row: &RoleAssignmentHistoryEntry| row.cursor.clone()
                                            cell_renderer=cells cursor_pagination=pager allow_infinite_scroll=false
                                            empty_message=if filtered {
                                                label("rbac.history.noMatches", "No recorded role changes match these filters.")
                                            } else {
                                                label("rbac.history.empty", "No recorded role changes.")
                                            }
                                            aria_label=label("rbac.history.title", "Role assignment history")
                                        />
                                    }.into_any()
                                }
                                Some((_, Err(_))) => view! {
                                    <p role="alert" class="text-destructive">{label("rbac.history.error", "Role history could not be loaded.")}</p>
                                }.into_any(),
                                _ => view! { <p role="status">{label("rbac.history.loading", "Loading history…")}</p> }.into_any(),
                            }
                        }}
                    </Suspense>
                </Show>
            </section>
        </Show>
    }
}
