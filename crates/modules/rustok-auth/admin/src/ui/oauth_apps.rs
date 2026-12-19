use super::access_signing::AccessSigningPanel;
use crate::core::{
    CreateOAuthAppForm, OAuthAppListItemViewModel, filter_oauth_apps, oauth_app_grid_columns,
    oauth_app_list_item_view, oauth_app_type_defaults, prepare_create_oauth_app_input,
    prepare_update_oauth_app_input,
};
use crate::i18n::t;
use crate::model::{AppType, OAuthApp, UserAdminScope};
use crate::transport::{
    CreateOAuthAppResult, create_oauth_app, list_oauth_apps, revoke_oauth_app,
    rotate_oauth_app_secret, update_oauth_app, user_creation_scope,
};
use crate::ui::components::Button;
use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_forms_leptos::{FormField, FormInput, FormLabel, FormTextarea};
use rustok_grid::{ColumnFilters, GridPagination, RowSelection};
use rustok_grid_leptos::DataGrid;
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Badge, BadgeVariant};

// A dialog belongs to the exact verified credential observed when it mounted.
// This is an intent fence; native and GraphQL operations still authorize independently.
fn oauth_form_scope(
    token: Option<String>,
    tenant: Option<String>,
) -> impl Fn() -> bool + Clone + Send + Sync + 'static {
    let auth = use_auth();
    let scope = auth.client_scope_untracked();
    move || {
        scope.is_ready()
            && auth.client_scope_untracked() == scope
            && token.as_deref().is_some_and(|value| !value.is_empty())
            && tenant
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
            && untrack(|| auth.get_token() == token && auth.get_tenant() == tenant)
    }
}

#[derive(Clone, PartialEq)]
enum ModalState {
    None,
    CreateApp,
    EditApp(OAuthApp),
    RotateSecret(OAuthApp),
    RevokeApp(OAuthApp),
    SecretRevealed { secret: String, rotated: bool },
}

fn oauth_labels() -> impl Fn(&str, &str) -> String + Copy {
    let locale = StoredValue::new(use_context::<UiRouteContext>().unwrap_or_default().locale);
    move |key, fallback| locale.with_value(|locale| t(locale.as_deref(), key, fallback))
}

#[component]
pub fn AppTypeBadge(app_type: AppType) -> impl IntoView {
    let label = oauth_labels();
    let (variant, label) = match app_type {
        AppType::Embedded => (
            BadgeVariant::Secondary,
            label("oauthApps.form.typeEmbedded", "Embedded"),
        ),
        AppType::FirstParty => (
            BadgeVariant::Default,
            label("oauthApps.form.typeFirstParty", "First Party"),
        ),
        AppType::Mobile => (
            BadgeVariant::Default,
            label("oauthApps.form.typeMobile", "Mobile"),
        ),
        AppType::Service => (
            BadgeVariant::Outline,
            label("oauthApps.form.typeService", "Service"),
        ),
        AppType::ThirdParty => (
            BadgeVariant::Warning,
            label("oauthApps.form.typeThirdParty", "Third Party"),
        ),
    };

    view! {
        <Badge variant=variant class="whitespace-nowrap">
            {label}
        </Badge>
    }
}

#[component]
pub fn OAuthAppsList(
    apps: Vec<OAuthApp>,
    loading: bool,
    on_edit_app: Callback<OAuthApp>,
    on_rotate_secret: Callback<OAuthApp>,
    on_revoke_app: Callback<OAuthApp>,
) -> impl IntoView {
    let label = oauth_labels();
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale;
    let is_ru = locale
        .as_deref()
        .map(|l| l.starts_with("ru"))
        .unwrap_or(false);
    let columns = oauth_app_grid_columns(locale.as_deref());

    let search = RwSignal::new(String::new());
    let filters = RwSignal::new(ColumnFilters::new());
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(1, 10, apps.len() as u64));

    let view_items: Vec<OAuthAppListItemViewModel> =
        apps.into_iter().map(oauth_app_list_item_view).collect();

    let filtered_items = Memo::new({
        let view_items = view_items.clone();
        move |_| {
            let s_val = search.get();
            let search_term = if s_val.trim().is_empty() {
                None
            } else {
                Some(s_val.as_str())
            };
            let list = filter_oauth_apps(&view_items, &filters.get(), search_term);
            pagination.update(|p| p.total = list.len() as u64);
            list
        }
    });

    let paged_items = Memo::new(move |_| {
        let list = filtered_items.get();
        let p = pagination.get();
        let start = (p.page.saturating_sub(1)) * p.page_size;
        list.into_iter()
            .skip(start)
            .take(p.page_size)
            .collect::<Vec<_>>()
    });

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        filters.set(new_filters);
    });

    let cell_on_edit = on_edit_app;
    let cell_on_rotate = on_rotate_secret;
    let cell_on_revoke = on_revoke_app;

    let cell_renderer = Callback::new(
        move |(item, col_id): (OAuthAppListItemViewModel, String)| match col_id.as_str() {
            "name" => {
                let name = item.app.name.clone();
                let slug = item.app.slug.clone();
                let desc = item.description.clone();
                let cap = item.capability_label;
                view! {
                    <div class="py-1">
                        <div class="font-medium text-foreground">{name}</div>
                        <div class="text-xs text-muted-foreground font-mono">{slug}</div>
                        {desc.map(|d| view! {
                            <div class="mt-1 max-w-xs text-xs text-muted-foreground truncate">{d}</div>
                        })}
                        <div class="mt-1.5 inline-flex rounded-full border border-border px-2 py-0.5 text-[11px] text-muted-foreground">
                            {cap}
                        </div>
                    </div>
                }
                .into_any()
            }
            "type" => {
                let app_type = item.app.app_type.clone();
                view! {
                    <div class="flex items-center justify-center py-1">
                        <AppTypeBadge app_type=app_type />
                    </div>
                }
                .into_any()
            }
            "scopes_grants" => {
                let scopes = item.scopes_summary.clone();
                let grants = item.grants_summary.clone();
                view! {
                    <div class="text-xs space-y-1 py-1">
                        <div>
                            <span class="font-medium text-foreground">{format!("{}: ", label("oauthApps.form.scopes", "Scopes"))}</span>
                            <span class="text-muted-foreground">{scopes}</span>
                        </div>
                        <div>
                            <span class="font-medium text-foreground">{format!("{}: ", label("oauthApps.form.grants", "Grant Types"))}</span>
                            <span class="text-muted-foreground">{grants}</span>
                        </div>
                    </div>
                }
                .into_any()
            }
            "client_id" => {
                let cid = item.client_id.clone();
                view! {
                    <span class="font-mono text-xs text-muted-foreground truncate max-w-[160px] inline-block">{cid}</span>
                }
                .into_any()
            }
            "tokens" => {
                let tokens = item.app.active_token_count;
                view! {
                    <span class="font-mono text-xs text-foreground">{tokens}</span>
                }
                .into_any()
            }
            "last_used" => {
                let last = item.last_used_at.clone();
                view! {
                    <span class="text-xs text-muted-foreground font-mono">{last}</span>
                }
                .into_any()
            }
            "actions" => {
                let app_for_edit = item.app.clone();
                let app_for_rotate = item.app.clone();
                let app_for_revoke = item.app.clone();
                let can_edit = item.app.can_edit;
                let can_rotate = item.app.can_rotate_secret;
                let can_revoke = item.app.can_revoke;
                let on_edit = cell_on_edit;
                let on_rotate = cell_on_rotate;
                let on_revoke = cell_on_revoke;
                view! {
                    <div class="flex items-center justify-end gap-1.5 py-1">
                        <Button
                            class="h-7 bg-transparent px-2.5 text-xs text-foreground shadow-none ring-1 ring-border hover:bg-accent disabled:opacity-40"
                            disabled=Signal::derive(move || !can_edit)
                            on_click=Callback::new(move |_| on_edit.run(app_for_edit.clone()))
                        >
                            {label("oauthApps.form.edit", "Edit")}
                        </Button>
                        <Button
                            class="h-7 bg-transparent px-2.5 text-xs text-foreground shadow-none ring-1 ring-border hover:bg-accent disabled:opacity-40"
                            disabled=Signal::derive(move || !can_rotate)
                            on_click=Callback::new(move |_| on_rotate.run(app_for_rotate.clone()))
                        >
                            {label("oauthApps.form.rotate", "Rotate Secret")}
                        </Button>
                        <Button
                            class="h-7 bg-destructive px-2.5 text-xs text-destructive-foreground hover:bg-destructive/90 disabled:opacity-40"
                            disabled=Signal::derive(move || !can_revoke)
                            on_click=Callback::new(move |_| on_revoke.run(app_for_revoke.clone()))
                        >
                            {label("oauthApps.form.revoke", "Revoke")}
                        </Button>
                    </div>
                }
                .into_any()
            }
            _ => ().into_any(),
        },
    );

    view! {
        <div class="space-y-4">
            // Search input
            <div class="flex flex-col sm:flex-row gap-4">
                <div class="flex-1">
                    <input
                        type="text"
                        placeholder={if is_ru { "Поиск по названию, slug, client ID..." } else { "Search by app name, slug, client ID..." }}
                        class="w-full px-3 py-2 border rounded-xl shadow-sm focus:ring-primary focus:border-primary text-sm bg-background border-border text-foreground placeholder:text-muted-foreground"
                        prop:value=move || search.get()
                        on:input=move |ev| search.set(event_target_value(&ev))
                    />
                </div>
            </div>

            // Selection toolbar
            <Show when=move || !selection.get().is_empty()>
                <div class="flex items-center justify-between gap-3 px-4 py-2.5 rounded-xl border border-primary/20 bg-primary/5 text-sm">
                    <div class="flex items-center gap-2">
                        <span class="font-medium text-foreground">
                            {move || format!("{} {} {}", selection.get().count(), if is_ru { "выбрано" } else { "selected" }, if is_ru { "приложений" } else { "apps" })}
                        </span>
                    </div>
                    <button
                        type="button"
                        class="h-6 px-2.5 rounded-lg text-xs text-muted-foreground hover:text-foreground transition border border-border bg-background"
                        on:click=move |_| selection.update(|s| s.clear())
                    >
                        {if is_ru { "Снять выбор" } else { "Clear" }}
                    </button>
                </div>
            </Show>

            // Modern DataGrid
            <DataGrid
                columns=columns
                data=Signal::derive(move || paged_items.get())
                key_fn=|item: &OAuthAppListItemViewModel| item.app.id.to_string()
                cell_renderer=cell_renderer
                is_loading=Signal::derive(move || loading)
                empty_message=if is_ru { "Подключенные приложения не найдены.".to_string() } else { "No app connections found.".to_string() }
                selection=selection
                pagination=pagination
                filters=filters
                on_filter_change=on_filters_change
                on_row_click=Callback::new(|_| ())
            />
        </div>
    }
}

#[component]
pub fn CreateAppForm(
    token: Option<String>,
    tenant: Option<String>,
    on_success: impl Fn(CreateOAuthAppResult) + Send + Sync + 'static + Clone,
    on_cancel: impl Fn() + Send + Sync + 'static + Clone,
) -> impl IntoView {
    let label = oauth_labels();
    let (name, set_name) = signal(String::new());
    let (slug, set_slug) = signal(String::new());
    let (description, set_description) = signal(String::new());
    let (icon_url, set_icon_url) = signal(String::new());
    let (app_type, set_app_type) = signal("ThirdParty".to_string());
    let initial_defaults = oauth_app_type_defaults("ThirdParty");
    let (redirect_uris, set_redirect_uris) = signal(initial_defaults.redirect_uris.to_string());
    let (scopes, set_scopes) = signal(String::new());
    let (grant_types, set_grant_types) = signal(initial_defaults.grant_types.to_string());
    let (granted_permissions, set_granted_permissions) = signal(String::new());
    let (submitting, set_submitting) = signal(false);
    let (error, set_error) = signal(None::<String>);

    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let uncertain_message = StoredValue::new(t(
        locale.as_deref(),
        "oauthApps.operationUnconfirmed",
        "Operation not confirmed. Close this dialog and reload the app list before trying again.",
    ));
    let scope_is_current = oauth_form_scope(token.clone(), tenant.clone());
    let (unconfirmed, set_unconfirmed) = signal(false);
    let submit = move || {
        if submitting.try_get_untracked() != Some(false)
            || unconfirmed.try_get_untracked() != Some(false)
            || !scope_is_current()
        {
            return;
        }
        let Some(token_value) = token.clone() else {
            set_error.set(Some("Sign in again to manage app connections.".to_string()));
            return;
        };

        let tenant_value = tenant.clone();
        let input = prepare_create_oauth_app_input(CreateOAuthAppForm {
            name: name.get_untracked(),
            slug: slug.get_untracked(),
            description: description.get_untracked(),
            icon_url: icon_url.get_untracked(),
            app_type: app_type.get_untracked(),
            redirect_uris: redirect_uris.get_untracked(),
            scopes: scopes.get_untracked(),
            grant_types: grant_types.get_untracked(),
            granted_permissions: granted_permissions.get_untracked(),
        });
        if input
            .grant_types
            .iter()
            .any(|grant| grant == "client_credentials")
            && input.granted_permissions.is_empty()
        {
            set_error.set(Some(
                "Client credentials require at least one granted permission.".to_string(),
            ));
            return;
        }
        let on_success = on_success.clone();

        set_submitting.set(true);
        set_error.set(None);

        let scope_is_current = scope_is_current.clone();
        spawn_local(async move {
            let result = create_oauth_app(Some(token_value), tenant_value, input).await;
            if submitting.try_get_untracked() != Some(true) || !scope_is_current() {
                return;
            }

            set_submitting.set(false);
            match result {
                Ok(res) => on_success(res),
                Err(_) => {
                    set_unconfirmed.set(true);
                    set_error.set(uncertain_message.try_get_value());
                }
            }
        });
    };

    view! {
        <div class="space-y-4">
            <h3 class="text-lg font-medium">{label("oauthApps.form.createTitle", "Create New Connected App")}</h3>
            <fieldset disabled=move || submitting.get() || unconfirmed.get() class="space-y-4">

            <FormField name="name" id="oauth-create-name">

                <FormLabel>{label("oauthApps.form.name", "App Name")}</FormLabel>

                <FormInput value=name on_input=move |value: String| set_name.set(value) placeholder="My Integration" />

            </FormField>
            <FormField name="slug" id="oauth-create-slug">
                <FormLabel>{label("oauthApps.form.slug", "Slug / Bundle ID")}</FormLabel>
                <FormInput value=slug on_input=move |value: String| set_slug.set(value) placeholder="com.example.app" />
            </FormField>
            <FormField name="icon_url" id="oauth-create-icon-url">
                <FormLabel>{label("oauthApps.form.icon", "Icon URL")}</FormLabel>
                <FormInput value=icon_url on_input=move |value: String| set_icon_url.set(value) placeholder="https://example.com/icon.png" input_type="url" />
            </FormField>

            <FormField name="description" id="oauth-create-description">
                <FormLabel>{label("oauthApps.form.description", "Description")}</FormLabel>
                <FormTextarea value=description on_input=move |value: String| set_description.set(value) rows=3 />
            </FormField>

            <div class="flex flex-col gap-2">
                <label for="oauth-create-app-type" class="text-sm font-medium">{label("oauthApps.form.type", "App Type")}</label>
                <select id="oauth-create-app-type"
                    class="h-10 rounded-md border border-input bg-background px-3 py-2 text-sm"
                    prop:value=app_type
                    on:change=move |ev| {
                        let next = event_target_value(&ev);
                        set_app_type.set(next.clone());
                        let defaults = oauth_app_type_defaults(&next);
                        set_redirect_uris.set(defaults.redirect_uris.to_string());
                        set_grant_types.set(defaults.grant_types.to_string());
                        set_granted_permissions.set(String::new());
                    }
                >
                    <option value="ThirdParty">{label("oauthApps.form.typeThirdParty", "Third Party")}</option>
                    <option value="Mobile">{label("oauthApps.form.typeMobile", "Mobile")}</option>
                    <option value="Service">{label("oauthApps.form.typeService", "Service")}</option>
                </select>
            </div>

            <FormField name="redirect_uris" id="oauth-create-redirect-uris">
                <FormLabel>{label("oauthApps.form.redirect", "Redirect URIs")}</FormLabel>
                <FormTextarea value=redirect_uris on_input=move |value: String| set_redirect_uris.set(value) rows=3 placeholder={label("oauthApps.form.redirectHint", "One URI per line; use HTTPS for web apps")} class="font-mono" />
            </FormField>

            <FormField name="scopes" id="oauth-create-scopes">
                <FormLabel>{label("oauthApps.form.scopes", "Scopes")}</FormLabel>
                <FormTextarea value=scopes on_input=move |value: String| set_scopes.set(value) rows=3 class="font-mono" />
            </FormField>

            <FormField name="grant_types" id="oauth-create-grant-types">
                <FormLabel>{label("oauthApps.form.grants", "Grant Types")}</FormLabel>
                <FormTextarea value=grant_types on_input=move |value: String| set_grant_types.set(value) rows=3 class="font-mono" />
            </FormField>


            <div class="flex flex-col gap-2">
                <label class="text-sm font-medium" for="oauth-granted-permissions">
                    {label("oauthApps.form.permissions", "Granted Permissions")}
                </label>
                <textarea
                    id="oauth-granted-permissions"
                    class="min-h-20 rounded-md border border-input bg-background px-3 py-2 text-sm font-mono"
                    prop:value=granted_permissions
                    placeholder={label("oauthApps.form.permissionsPlaceholder", "One permission per line (resource:action)")}
                    on:input=move |ev| set_granted_permissions.set(event_target_value(&ev))
                />
                <p class="text-sm text-muted-foreground">{label("oauthApps.form.permissionsHint", "Required for client_credentials. Scopes are configured separately.")}</p>
            </div>

            </fieldset>
            <Show when=move || error.get().is_some()>
                <div role="alert" class="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive">
                    {move || error.get().unwrap_or_default()}
                </div>
            </Show>

            <div class="flex items-center gap-2 pt-2">
                <Button
                    disabled=Signal::derive(move || submitting.get() || unconfirmed.get())
                    on_click=Callback::new(move |_| submit())
                >
                    {move || if submitting.get() { label("oauthApps.form.creating", "Creating...") } else { label("oauthApps.form.create", "Create App") }}
                </Button>
                <Button
                    class="bg-transparent text-foreground shadow-none ring-1 ring-border hover:bg-accent"
                    disabled=Signal::derive(move || submitting.get())
                    on_click=Callback::new(move |_| {
                        if submitting.try_get_untracked() == Some(false) { on_cancel(); }
                    })
                >
                    {label("oauthApps.form.cancel", "Cancel")}
                </Button>
            </div>
        </div>
    }
}

#[component]
pub fn EditAppForm(
    token: Option<String>,
    tenant: Option<String>,
    app: OAuthApp,
    on_success: impl Fn(OAuthApp) + Send + Sync + 'static + Clone,
    on_cancel: impl Fn() + Send + Sync + 'static + Clone,
) -> impl IntoView {
    let label = oauth_labels();
    let (name, set_name) = signal(app.name.clone());
    let (description, set_description) = signal(app.description.clone().unwrap_or_default());
    let (icon_url, set_icon_url) = signal(app.icon_url.clone().unwrap_or_default());
    let (redirect_uris, set_redirect_uris) = signal(app.redirect_uris.join("\n"));
    let (scopes, set_scopes) = signal(app.scopes.join("\n"));
    let (grant_types, set_grant_types) = signal(app.grant_types.join("\n"));
    let (granted_permissions, set_granted_permissions) = signal(app.granted_permissions.join("\n"));
    let (submitting, set_submitting) = signal(false);
    let (error, set_error) = signal(None::<String>);

    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let uncertain_message = StoredValue::new(t(
        locale.as_deref(),
        "oauthApps.operationUnconfirmed",
        "Operation not confirmed. Close this dialog and reload the app list before trying again.",
    ));
    let scope_is_current = oauth_form_scope(token.clone(), tenant.clone());
    let (unconfirmed, set_unconfirmed) = signal(false);
    let submit = move || {
        if submitting.try_get_untracked() != Some(false)
            || unconfirmed.try_get_untracked() != Some(false)
            || !scope_is_current()
        {
            return;
        }
        let Some(token_value) = token.clone() else {
            set_error.set(Some("Sign in again to manage app connections.".to_string()));
            return;
        };

        let tenant_value = tenant.clone();
        let on_success = on_success.clone();
        let input = prepare_update_oauth_app_input(
            name.get_untracked(),
            description.get_untracked(),
            icon_url.get_untracked(),
            redirect_uris.get_untracked(),
            scopes.get_untracked(),
            grant_types.get_untracked(),
            granted_permissions.get_untracked(),
        );
        if input
            .grant_types
            .iter()
            .any(|grant| grant == "client_credentials")
            && input.granted_permissions.is_empty()
        {
            set_error.set(Some(
                "Client credentials require at least one granted permission.".to_string(),
            ));
            return;
        }

        set_submitting.set(true);
        set_error.set(None);

        let app_id = app.id;
        let scope_is_current = scope_is_current.clone();
        spawn_local(async move {
            let result = update_oauth_app(Some(token_value), tenant_value, app_id, input).await;
            if submitting.try_get_untracked() != Some(true) || !scope_is_current() {
                return;
            }

            set_submitting.set(false);
            match result {
                Ok(response) => on_success(response),
                Err(_) => {
                    set_unconfirmed.set(true);
                    set_error.set(uncertain_message.try_get_value());
                }
            }
        });
    };

    view! {
        <div class="space-y-4">
            <h3 class="text-lg font-medium">{label("oauthApps.form.editTitle", "Edit App Connection")}</h3>
            <fieldset disabled=move || submitting.get() || unconfirmed.get() class="space-y-4">

            <FormField name="name" id="oauth-edit-name">

                <FormLabel>{label("oauthApps.form.name", "App Name")}</FormLabel>

                <FormInput value=name on_input=move |value: String| set_name.set(value) placeholder="My Integration" />

            </FormField>
            <FormField name="icon_url" id="oauth-edit-icon-url">
                <FormLabel>{label("oauthApps.form.icon", "Icon URL")}</FormLabel>
                <FormInput value=icon_url on_input=move |value: String| set_icon_url.set(value) placeholder="https://example.com/icon.png" input_type="url" />
            </FormField>

            <FormField name="description" id="oauth-edit-description">
                <FormLabel>{label("oauthApps.form.description", "Description")}</FormLabel>
                <FormTextarea value=description on_input=move |value: String| set_description.set(value) rows=3 />
            </FormField>

            <FormField name="redirect_uris" id="oauth-edit-redirect-uris">
                <FormLabel>{label("oauthApps.form.redirect", "Redirect URIs")}</FormLabel>
                <FormTextarea value=redirect_uris on_input=move |value: String| set_redirect_uris.set(value) rows=3 placeholder={label("oauthApps.form.redirectHint", "One URI per line; use HTTPS for web apps")} class="font-mono" />
            </FormField>

            <FormField name="scopes" id="oauth-edit-scopes">
                <FormLabel>{label("oauthApps.form.scopes", "Scopes")}</FormLabel>
                <FormTextarea value=scopes on_input=move |value: String| set_scopes.set(value) rows=3 class="font-mono" />
            </FormField>

            <FormField name="grant_types" id="oauth-edit-grant-types">
                <FormLabel>{label("oauthApps.form.grants", "Grant Types")}</FormLabel>
                <FormTextarea value=grant_types on_input=move |value: String| set_grant_types.set(value) rows=3 class="font-mono" />
            </FormField>


            <div class="flex flex-col gap-2">
                <label class="text-sm font-medium" for="oauth-granted-permissions">
                    {label("oauthApps.form.permissions", "Granted Permissions")}
                </label>
                <textarea
                    id="oauth-granted-permissions"
                    class="min-h-20 rounded-md border border-input bg-background px-3 py-2 text-sm font-mono"
                    prop:value=granted_permissions
                    placeholder={label("oauthApps.form.permissionsPlaceholder", "One permission per line (resource:action)")}
                    on:input=move |ev| set_granted_permissions.set(event_target_value(&ev))
                />
                <p class="text-sm text-muted-foreground">{label("oauthApps.form.permissionsHint", "Required for client_credentials. Scopes are configured separately.")}</p>
            </div>

            </fieldset>
            <Show when=move || error.get().is_some()>
                <div role="alert" class="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive">
                    {move || error.get().unwrap_or_default()}
                </div>
            </Show>

            <div class="flex items-center gap-2 pt-2">
                <Button
                    disabled=Signal::derive(move || submitting.get() || unconfirmed.get())
                    on_click=Callback::new(move |_| submit())
                >
                    {move || if submitting.get() { label("oauthApps.form.saving", "Saving...") } else { label("oauthApps.form.save", "Save Changes") }}
                </Button>
                <Button
                    class="bg-transparent text-foreground shadow-none ring-1 ring-border hover:bg-accent"
                    disabled=Signal::derive(move || submitting.get())
                    on_click=Callback::new(move |_| {
                        if submitting.try_get_untracked() == Some(false) { on_cancel(); }
                    })
                >
                    {label("oauthApps.form.cancel", "Cancel")}
                </Button>
            </div>
        </div>
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SecretRotationDialogState {
    Ready,
    SignInRequired,
    Pending,
    Unconfirmed,
}

#[component]
pub fn RotateSecretDialog(
    app: OAuthApp,
    on_success: impl Fn(String) + Send + Sync + 'static + Clone,
    on_cancel: impl Fn() + Send + Sync + 'static + Clone,
) -> impl IntoView {
    let label = oauth_labels();
    use SecretRotationDialogState::{Pending, Ready, SignInRequired, Unconfirmed};

    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let close_label = t(locale.as_deref(), "oauthApps.rotation.close", "Close");
    let sign_in = t(
        locale.as_deref(),
        "oauthApps.rotation.signIn",
        "Sign in again to manage app connections.",
    );
    let unconfirmed = t(
        locale.as_deref(),
        "oauthApps.rotation.unconfirmed",
        "Rotation was not confirmed. The old secret may no longer work. Check whether your integration can still authenticate before starting another rotation.",
    );
    let auth = use_auth();
    let scope = auth.client_scope_untracked();
    let (original_token, original_tenant) = untrack(|| (auth.get_token(), auth.get_tenant()));
    let scope_is_current = oauth_form_scope(original_token, original_tenant);
    let name = app.name.clone();
    let (state, set_state) = signal(Ready);

    let rotate = move || {
        if !matches!(state.try_get_untracked(), Some(Ready | SignInRequired)) {
            return;
        }

        let (token, tenant) = untrack(|| (auth.get_token(), auth.get_tenant()));
        if !scope.is_ready()
            || auth.client_scope_untracked() != scope
            || !scope_is_current()
            || token.is_none()
            || tenant.is_none()
        {
            set_state.set(SignInRequired);
            return;
        }

        let auth = auth.clone();
        let on_success = on_success.clone();
        let app_id = app.id;
        set_state.set(Pending);

        let scope_is_current = scope_is_current.clone();
        spawn_local(async move {
            let result = rotate_oauth_app_secret(token, tenant, app_id).await;
            if state.try_get_untracked() != Some(Pending) {
                return;
            }
            match result {
                Ok(response) if auth.client_scope_untracked() == scope && scope_is_current() => {
                    on_success(response.client_secret);
                }
                _ => set_state.set(Unconfirmed),
            }
        });
    };

    view! {
        <div class="space-y-4">
            <h3 class="text-lg font-medium">{label("oauthApps.form.rotateTitle", "Rotate Client Secret")}</h3>
            <p class="text-sm text-slate-500">
                "Rotate the secret for "<span class="font-semibold">{name}</span>"."
                <br/>
                {label("oauthApps.form.rotationNotice", "The old secret stops working immediately. Tokens for confidential access are revoked.")}
                <br/>
                {label("oauthApps.form.rotationBrowser", "First-party browser sign-ins are not affected.")}
            </p>

            <div class="text-sm text-destructive" role="alert">
                {move || match state.get() {
                    SignInRequired => sign_in.clone(),
                    Unconfirmed => unconfirmed.clone(),
                    _ => String::new(),
                }}
            </div>

            <div class="flex items-center gap-2 pt-2">
                <Button
                    class="bg-destructive text-destructive-foreground hover:bg-destructive/90"
                    disabled=Signal::derive(move || matches!(state.get(), Pending | Unconfirmed))
                    on_click=Callback::new(move |_| rotate())
                >
                    {move || if state.get() == Pending { label("oauthApps.form.rotating", "Rotating...") } else { label("oauthApps.form.rotate", "Rotate Secret") }}
                </Button>
                <Button
                    class="bg-transparent text-foreground shadow-none ring-1 ring-border hover:bg-accent"
                    disabled=Signal::derive(move || state.get() == Pending)
                    on_click=Callback::new(move |_| {
                        if matches!(state.try_get_untracked(), Some(Ready | SignInRequired | Unconfirmed)) {
                            on_cancel();
                        }
                    })
                >
                    {move || if state.get() == Unconfirmed { close_label.clone() } else { label("oauthApps.form.cancel", "Cancel") }}
                </Button>
            </div>
        </div>
    }
}

#[component]
pub fn RevokeAppDialog(
    token: Option<String>,
    tenant: Option<String>,
    app: OAuthApp,
    on_success: impl Fn() + Send + Sync + 'static + Clone,
    on_cancel: impl Fn() + Send + Sync + 'static + Clone,
) -> impl IntoView {
    let label = oauth_labels();
    let name = app.name.clone();
    let (submitting, set_submitting) = signal(false);
    let (error, set_error) = signal(None::<String>);

    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let uncertain_message = StoredValue::new(t(
        locale.as_deref(),
        "oauthApps.operationUnconfirmed",
        "Operation not confirmed. Close this dialog and reload the app list before trying again.",
    ));
    let scope_is_current = oauth_form_scope(token.clone(), tenant.clone());
    let (unconfirmed, set_unconfirmed) = signal(false);
    let revoke = move || {
        if submitting.try_get_untracked() != Some(false)
            || unconfirmed.try_get_untracked() != Some(false)
            || !scope_is_current()
        {
            return;
        }
        let Some(token_value) = token.clone() else {
            set_error.set(Some("Sign in again to manage app connections.".to_string()));
            return;
        };

        let tenant_value = tenant.clone();
        let on_success = on_success.clone();
        let app_id = app.id;

        set_submitting.set(true);
        set_error.set(None);

        let scope_is_current = scope_is_current.clone();
        spawn_local(async move {
            let result = revoke_oauth_app(Some(token_value), tenant_value, app_id).await;
            if submitting.try_get_untracked() != Some(true) || !scope_is_current() {
                return;
            }

            set_submitting.set(false);
            match result {
                Ok(_) => on_success(),
                Err(_) => {
                    set_unconfirmed.set(true);
                    set_error.set(uncertain_message.try_get_value());
                }
            }
        });
    };

    view! {
        <div class="space-y-4">
            <h3 class="text-lg font-medium text-red-600">{label("oauthApps.form.revokeTitle", "Revoke OAuth Application")}</h3>
            <p class="text-sm text-slate-500">
                "Revoke access for "<span class="font-semibold">{name}</span>" and invalidate all active tokens."
            </p>

            <Show when=move || error.get().is_some()>
                <div class="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive">
                    {move || error.get().unwrap_or_default()}
                </div>
            </Show>

            <div class="flex items-center gap-2 pt-2">
                <Button
                    class="bg-destructive text-destructive-foreground hover:bg-destructive/90"
                    disabled=Signal::derive(move || submitting.get() || unconfirmed.get())
                    on_click=Callback::new(move |_| revoke())
                >
                    {move || if submitting.get() { label("oauthApps.form.revoking", "Revoking...") } else { label("oauthApps.form.revokeSubmit", "Revoke Application") }}
                </Button>
                <Button
                    class="bg-transparent text-foreground shadow-none ring-1 ring-border hover:bg-accent"
                    disabled=Signal::derive(move || submitting.get())
                    on_click=Callback::new(move |_| {
                        if submitting.try_get_untracked() == Some(false) { on_cancel(); }
                    })
                >
                    {label("oauthApps.form.cancel", "Cancel")}
                </Button>
            </div>
        </div>
    }
}

#[component]
pub fn OAuthAppsPage() -> impl IntoView {
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let sign_in = t(
        locale.as_deref(),
        "oauthApps.rotation.signIn",
        "Sign in again to manage app connections.",
    );
    let workspace_scope = Memo::new(move |_| {
        let scope = auth.client_scope();
        let token = token.get();
        let tenant = tenant.get();
        if !scope.is_ready()
            || tenant
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
        {
            return None;
        }
        user_creation_scope(token.as_deref(), tenant).map(|expected| (scope.generation, expected))
    });
    view! {
        {move || match workspace_scope.get() {
            Some((generation, expected)) => view! {
                <OAuthAppsWorkspace generation=generation expected=expected />
            }.into_any(),
            None => view! { <p role="status">{sign_in.clone()}</p> }.into_any(),
        }}
    }
}

fn current_oauth_apps_result(
    response: Option<(u64, Result<Vec<OAuthApp>, String>)>,
    scope_current: bool,
    refresh: u64,
) -> Option<Result<Vec<OAuthApp>, String>> {
    let (observed_refresh, result) = response?;
    (scope_current && observed_refresh == refresh).then_some(result)
}

#[component]
fn OAuthAppsWorkspace(generation: u64, expected: UserAdminScope) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale_stored = StoredValue::new(route_context.locale);
    let t_local = move |key: &str, fallback: &str| {
        locale_stored.with_value(|l| t(l.as_deref(), key, fallback))
    };
    let token = use_token();
    let tenant = use_tenant();
    let auth = use_auth();
    let expected = StoredValue::new(expected);
    let scope_current = Signal::derive(move || {
        let scope = auth.client_scope();
        scope.is_ready()
            && scope.generation == generation
            && expected.with_value(|expected| {
                user_creation_scope(token.get().as_deref(), tenant.get()).as_ref() == Some(expected)
            })
    });
    let (refresh_counter, set_refresh_counter) = signal(0u64);
    let (modal_state, set_modal_state) = signal(ModalState::None);
    let apps = Resource::new(
        move || {
            (
                scope_current.get(),
                refresh_counter.get(),
                token.get(),
                tenant.get(),
            )
        },
        move |(current, refresh, token, tenant)| async move {
            let result = if current {
                list_oauth_apps(token, tenant).await
            } else {
                Err("OAuth workspace scope changed".to_string())
            };
            (refresh, result)
        },
    );
    let current_apps = Signal::derive(move || {
        current_oauth_apps_result(apps.get(), scope_current.get(), refresh_counter.get())
    });
    let can_open = move || {
        scope_current.try_get_untracked() == Some(true)
            && modal_state.try_get_untracked() == Some(ModalState::None)
    };
    let on_edit = Callback::new(move |app: OAuthApp| {
        if can_open()
            && current_apps
                .try_get_untracked()
                .flatten()
                .is_some_and(|result| {
                    result.is_ok_and(|rows| rows.iter().any(|row| row == &app && row.can_edit))
                })
        {
            set_modal_state.set(ModalState::EditApp(app));
        }
    });
    let on_rotate = Callback::new(move |app: OAuthApp| {
        if can_open()
            && current_apps
                .try_get_untracked()
                .flatten()
                .is_some_and(|result| {
                    result.is_ok_and(|rows| {
                        rows.iter().any(|row| row == &app && row.can_rotate_secret)
                    })
                })
        {
            set_modal_state.set(ModalState::RotateSecret(app));
        }
    });
    let on_revoke = Callback::new(move |app: OAuthApp| {
        if can_open()
            && current_apps
                .try_get_untracked()
                .flatten()
                .is_some_and(|result| {
                    result.is_ok_and(|rows| rows.iter().any(|row| row == &app && row.can_revoke))
                })
        {
            set_modal_state.set(ModalState::RevokeApp(app));
        }
    });
    let close_modal = move || {
        if scope_current.try_get_untracked() == Some(true)
            && modal_state
                .try_get_untracked()
                .is_some_and(|state| state != ModalState::None)
        {
            // Closing an uncertain mutation is not confirmation of rollback.
            // Retire the old list before admitting another operation.
            batch(move || {
                set_refresh_counter.update(|value| *value = value.wrapping_add(1));
                set_modal_state.set(ModalState::None);
            });
        }
    };

    view! {
        <div class="space-y-6">
            <div class="flex flex-col gap-4 sm:flex-row sm:items-center sm:justify-between">
                <div>
                    <h2 class="text-2xl font-bold tracking-tight">
                        {t_local("oauthApps.title", "OAuth App Connections")}
                    </h2>
                    <p class="text-muted-foreground">
                        {t_local("oauthApps.description", "Manage manual integrations, inspect manifest-managed frontends, and rotate client credentials.")}
                    </p>
                </div>
                <Suspense fallback=|| ()>
                    <Button
                        disabled=Signal::derive(move || !scope_current.get() || !current_apps.with(|value| value.as_ref().is_some_and(Result::is_ok)) || modal_state.get() != ModalState::None)
                        on_click=Callback::new(move |_| {
                            if can_open() && current_apps.try_get_untracked().flatten().is_some_and(|result| result.is_ok()) {
                                set_modal_state.set(ModalState::CreateApp);
                            }
                        })
                    >
                        {t_local("oauthApps.create", "Create New App")}
                    </Button>
                </Suspense>
            </div>

            <AccessSigningPanel scope_current=scope_current />

            <Suspense fallback=move || view! { <p role="status">{t_local("oauthApps.loading", "Loading app connections…")}</p> }>
                {move || match current_apps.get() {
                    Some(Ok(rows)) => view! {
                        <OAuthAppsList apps=rows loading=false on_edit_app=on_edit on_rotate_secret=on_rotate on_revoke_app=on_revoke />
                    }.into_any(),
                    Some(Err(_)) => view! {
                        <div role="alert" class="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive">
                            {t_local("oauthApps.loadError", "App connections could not be loaded. Check access and reload.")}
                            <a href="" rel="external" class="ml-2 underline">{t_local("oauthApps.reload", "Reload")}</a>
                        </div>
                    }.into_any(),
                    None => view! { <p role="status">{t_local("oauthApps.loading", "Loading app connections…")}</p> }.into_any(),
                }}
            </Suspense>

            <Show when=move || scope_current.get() && modal_state.get() != ModalState::None>
                <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/50 px-4 backdrop-blur-sm">
                    <div class="w-full max-w-2xl rounded-lg border bg-background p-6 shadow-lg">
                        {move || match modal_state.get() {
                            ModalState::CreateApp => {
                                let close = close_modal;
                                let token_value = token.get();
                                let tenant_value = tenant.get();
                                view! {
                                    <CreateAppForm
                                        token=token_value
                                        tenant=tenant_value
                                        on_success=move |result| {
                                            if scope_current.try_get_untracked() != Some(true) || modal_state.try_get_untracked().is_none() { return; }
                                            if let Some(secret) = result.client_secret {
                                                set_modal_state.set(ModalState::SecretRevealed {
                                                    secret,
                                                    rotated: false,
                                                });
                                            } else {
                                                close();
                                            }
                                        }
                                        on_cancel=move || close()
                                    />
                                }
                                .into_any()
                            }
                            ModalState::EditApp(app) => {
                                let close = close_modal;
                                let token_value = token.get();
                                let tenant_value = tenant.get();
                                view! {
                                    <EditAppForm
                                        token=token_value
                                        tenant=tenant_value
                                        app=app
                                        on_success=move |_| {
                                            if scope_current.try_get_untracked() != Some(true) || modal_state.try_get_untracked().is_none() { return; }
                                            close();
                                        }
                                        on_cancel=move || close()
                                    />
                                }
                                .into_any()
                            }
                            ModalState::RotateSecret(app) => {
                                let close = close_modal;
                                view! {
                                    <RotateSecretDialog
                                        app=app
                                        on_success=move |new_secret| {
                                            if scope_current.try_get_untracked() != Some(true) || modal_state.try_get_untracked().is_none() { return; }
                                            set_modal_state.set(ModalState::SecretRevealed {
                                                secret: new_secret,
                                                rotated: true,
                                            });
                                        }
                                        on_cancel=move || close()
                                    />
                                }
                                .into_any()
                            }
                            ModalState::RevokeApp(app) => {
                                let close_for_success = close_modal;
                                let close_for_cancel = close_modal;
                                let token_value = token.get();
                                let tenant_value = tenant.get();
                                view! {
                                    <RevokeAppDialog
                                        token=token_value
                                        tenant=tenant_value
                                        app=app
                                        on_success=move || {
                                            if scope_current.try_get_untracked() != Some(true) || modal_state.try_get_untracked().is_none() { return; }
                                            close_for_success();
                                        }
                                        on_cancel=move || close_for_cancel()
                                    />
                                }
                                .into_any()
                            }
                            ModalState::SecretRevealed { secret, rotated } => {
                                let close = close_modal;
                                let title = if rotated {
                                    t_local("oauthApps.secret.rotated", "Client secret rotated.")
                                } else {
                                    t_local("oauthApps.secret.generated", "Client secret generated.")
                                };

                                view! {
                                    <div class="space-y-4">
                                        <h3 class="text-lg font-medium text-green-600">{title}</h3>
                                        <p class="text-sm">
                                            {t_local("oauthApps.secret.warning", "Store this secret safely. It will not be shown again.")}
                                        </p>

                                        <div class="break-all rounded border bg-slate-100 p-3 font-mono text-sm">
                                            {secret}
                                        </div>

                                        <Button class="w-full" on_click=Callback::new(move |_| close())>
                                            {t_local("oauthApps.secret.saved", "I have saved it")}
                                        </Button>
                                    </div>
                                }
                                .into_any()
                            }
                            ModalState::None => view! { <div></div> }.into_any(),
                        }}
                    </div>
                </div>
            </Show>
        </div>
    }
}

#[cfg(test)]
mod oauth_workspace_tests {
    use super::current_oauth_apps_result;

    #[test]
    fn only_the_current_scope_and_refresh_can_publish_the_list() {
        let list = || Some((4, Ok(Vec::new())));
        assert!(current_oauth_apps_result(list(), true, 4).unwrap().is_ok());
        assert!(current_oauth_apps_result(list(), false, 4).is_none());
        assert!(current_oauth_apps_result(list(), true, 5).is_none());
        assert!(current_oauth_apps_result(None, true, 4).is_none());
        let failed = Some((4, Err("owner denied".into())));
        assert!(current_oauth_apps_result(failed, true, 4).unwrap().is_err());
    }
}
