use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_grid::{ColumnFilters, GridPagination, RowSelection};
use rustok_grid_leptos::DataGrid;
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, Input, Label, Select, SelectOption, Size, Textarea};

use crate::core::{
    RbacPermissionRowViewModel, build_rbac_admin_overview_view_model, build_rbac_permission_rows,
    filter_rbac_permission_rows, filter_rbac_roles, format_rbac_admin_bootstrap_error,
    parse_role_permission_text, rbac_permission_grid_columns, rbac_role_grid_columns,
    role_permissions_for_edit,
};
use crate::i18n::t;
use crate::model::{RbacGrantReplacement, RbacRoleTarget, RbacRoleInfo};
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
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let locale_source = locale.clone();
    let (refresh_epoch, set_refresh_epoch) = signal(0_u64);

    let bootstrap = loaded_resource(
        move || {
            (
                token.get(),
                tenant.get(),
                current_user.get(),
                locale_source.clone(),
                refresh_epoch.get(),
            )
        },
        move |(token, tenant, user, locale, _)| async move {
            transport::fetch_bootstrap(token, tenant, locale, user).await
        },
    );
    let on_mutated = Callback::new(move |_| {
        set_refresh_epoch.update(|epoch| *epoch = epoch.wrapping_add(1));
    });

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

            <Suspense fallback=move || view! { <div class="h-32 animate-pulse rounded-2xl bg-muted"></div> }>
                {move || {
                    let loc = locale.clone();
                    rbac_bootstrap.get().map(move |result| match result {
                        Ok(data) => {
                            let current_permissions = data
                                .granted_permissions
                                .iter()
                                .filter_map(|permission| permission.parse::<rustok_api::Permission>().ok())
                                .collect::<Vec<_>>();
                            let can_manage_roles = rustok_api::has_any_effective_permission(
                                &current_permissions,
                                &[
                                    rustok_api::Permission::SETTINGS_MANAGE,
                                    rustok_api::Permission::USERS_MANAGE,
                                ],
                            );
                            let loc_str = loc.as_deref();
                            let view_model = build_rbac_admin_overview_view_model(loc_str, data.clone());
                            let granted_permissions = view_model.granted_permissions;
                            let permission_rows = build_rbac_permission_rows(&data.module_permissions, &data.roles);
                            let role_token = token.get();
                            let role_tenant = tenant.get();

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

                                <RbacRolesGridSection
                                    roles=data.roles
                                    locale=loc.clone()
                                    token=role_token
                                    tenant=role_tenant
                                    can_manage_roles=can_manage_roles
                                    on_mutated=on_mutated
                                />

                                <RbacPermissionsGridSection rows=permission_rows locale=loc.clone() />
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

#[component]
fn RbacRolesGridSection(
    roles: Vec<RbacRoleInfo>,
    locale: Option<String>,
    token: Option<String>,
    tenant: Option<String>,
    can_manage_roles: bool,
    on_mutated: Callback<()>,
) -> impl IntoView {
    let loc_str = locale.as_deref();
    let is_ru = loc_str
        .map(|locale| locale.starts_with("ru"))
        .unwrap_or(false);
    let columns = rbac_role_grid_columns(loc_str, can_manage_roles);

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
    let (pending_delete, set_pending_delete) = signal(None::<RbacRoleTarget>);
    let (saving, set_saving) = signal(false);
    let (error, set_error) = signal(None::<String>);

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

    let open_create = Callback::new(move |_| {
        set_editing_role.set(None);
        set_name.set(String::new());
        set_slug.set(String::new());
        set_description.set(String::new());
        set_permissions_text.set(String::new());
        set_pending_delete.set(None);
        set_error.set(None);
        set_editor_open.set(true);
    });

    let open_edit = Callback::new(move |role: RbacRoleInfo| {
        if saving.get_untracked() || role.id.is_none() {
            return;
        }
        set_name.set(role.display_name.clone());
        set_slug.set(role.slug.clone());
        set_description.set(role.description.clone().unwrap_or_default());
        set_permissions_text.set(role_permissions_for_edit(&role).join("\n"));
        set_editing_role.set(Some(role));
        set_pending_delete.set(None);
        set_error.set(None);
        set_editor_open.set(true);
    });

    let request_delete = Callback::new(move |target: RbacRoleTarget| {
        if saving.get_untracked() {
            return;
        }
        set_pending_delete.set(Some(target));
        set_error.set(None);
        set_editor_open.set(false);
    });

    let token_for_save = token.clone();
    let tenant_for_save = tenant.clone();
    let locale_for_save = locale.clone();
    let on_mutated_after_save = on_mutated;
    let save_role = Callback::new(move |_| {
        if saving.get_untracked() {
            return;
        }
        let editing = editing_role.get_untracked();
        let edit_target = match &editing {
            Some(role) => {
                let Some(role_id) = role.id.clone() else { return };
                Some(RbacRoleTarget { slug: role.slug.clone(), role_id })
            }
            None => None,
        };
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
        let grant_replacement = editing.as_ref().and_then(|role| {
            (role.slug != "super_admin" && role_permissions_for_edit(role) != permission_values)
                .then(|| RbacGrantReplacement {
                    permissions: permission_values.clone(),
                    expected_snapshot: role.grant_snapshot.clone(),
                })
        });

        let token = token_for_save.clone();
        let tenant = tenant_for_save.clone();
        let locale = locale_for_save.clone();
        set_saving.set(true);
        set_error.set(None);
        let on_mutated = on_mutated_after_save;

        spawn_local(async move {
            let result = match edit_target {
                Some(target) => {
                    transport::update_role(
                        token,
                        tenant,
                        locale,
                        target,
                        name_value,
                        description_value,
                        grant_replacement,
                    )
                    .await
                }
                None => {
                    transport::create_role(
                        token,
                        tenant,
                        locale,
                        name_value,
                        slug_value,
                        description_value,
                        permission_values,
                    )
                    .await
                }
            };

            set_saving.set(false);
            match result {
                Ok(updated_role) => {
                    roles.update(|items| {
                        if let Some(existing) =
                            items.iter_mut().find(|item| item.id.is_some() && item.id == updated_role.id)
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
                Err(transport_error) => set_error.set(Some(transport_error.to_string())),
            }
        });
    });

    let token_for_delete = token.clone();
    let tenant_for_delete = tenant.clone();
    let locale_for_delete = locale.clone();
    let on_mutated_after_delete = on_mutated;
    let confirm_delete = Callback::new(move |_| {
        if saving.get_untracked() {
            return;
        }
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
            let result = transport::delete_role(token, tenant, locale, target.clone()).await;
            set_saving.set(false);
            match result {
                Ok(()) => {
                    roles.update(|items| items.retain(|role| role.id.as_deref() != Some(target.role_id.as_str())));
                    set_pending_delete.set(None);
                    set_error.set(None);
                    on_mutated.run(());
                }
                Err(transport_error) => set_error.set(Some(transport_error.to_string())),
            }
        });
    });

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
                let delete_target = item.id.filter(|_| item.slug != "super_admin").map(|role_id| {
                    RbacRoleTarget {
                        slug: item.slug,
                        role_id,
                    }
                });
                let edit_callback = open_edit;
                let delete_callback = request_delete;
                view! {
                    <div class="flex items-center justify-center gap-2">
                        <Button
                            variant=ButtonVariant::Outline
                            size=Size::Sm
                            disabled=missing_role_id
                            on_click=Box::new(move || edit_callback.run(role_for_edit.clone()))
                        >
                            {edit_label.get_value()}
                        </Button>
                        {delete_target.map(|target| view! {
                            <Button
                                variant=ButtonVariant::Destructive
                                size=Size::Sm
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
    let editor_disabled = Signal::derive(move || saving.get());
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
                    {can_manage_roles.then(|| view! {
                        <Button on_click=Box::new(move || open_create.run(()))>
                            {create_label.clone()}
                        </Button>
                    })}
                </div>
            </div>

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
                    <Show when=move || error.get().is_some()>
                        <div class="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive">
                            {move || error.get().unwrap_or_default()}
                        </div>
                    </Show>
                    <div class="flex items-center gap-2">
                        <Button
                            disabled=editor_disabled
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
                            let slug = target.slug;
                            if is_ru { format!("Удалить роль «{slug}»?") } else { format!("Delete role “{slug}”?") }
                        }).unwrap_or_default()}
                    </p>
                    <p class="text-xs text-muted-foreground">{delete_help.get_value()}</p>
                    <Show when=move || error.get().is_some()>
                        <div class="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive">
                            {move || error.get().unwrap_or_default()}
                        </div>
                    </Show>
                    <div class="flex items-center gap-2">
                        <Button
                            variant=ButtonVariant::Destructive
                            disabled=Signal::derive(move || saving.get())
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
    rows: Vec<RbacPermissionRowViewModel>,
    locale: Option<String>,
) -> impl IntoView {
    let loc_str = locale.as_deref();
    let is_ru = loc_str
        .map(|locale| locale.starts_with("ru"))
        .unwrap_or(false);
    let columns = rbac_permission_grid_columns(loc_str);

    let mut available_modules: Vec<String> =
        rows.iter().map(|row| row.module_slug.clone()).collect();
    available_modules.sort();
    available_modules.dedup();

    let (search, set_search) = signal(String::new());
    let (selected_module, set_selected_module) = signal(String::from("all"));
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(1, 25, rows.len() as u64));
    let filters = RwSignal::new(ColumnFilters::new());
    let stored_rows = StoredValue::new(rows);

    let module_options = Signal::derive(move || {
        let mut options = vec![SelectOption::new(
            "all",
            if is_ru {
                "Все модули"
            } else {
                "All modules"
            },
        )];
        options.extend(
            available_modules
                .iter()
                .cloned()
                .map(|module| SelectOption::new(module.clone(), module)),
        );
        options
    });

    let filtered_rows = Memo::new(move |_| {
        let query = search.get();
        let module = selected_module.get();
        let all = stored_rows.get_value();
        let list = filter_rbac_permission_rows(&all, &query, Some(module.as_str()));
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
