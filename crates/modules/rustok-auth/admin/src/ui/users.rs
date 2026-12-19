use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_query_map};
use leptos_use::use_debounce_fn;
use rustok_auth_ui::model::ClientAuthScope;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_forms_leptos::{FormField, FormInput, FormLabel};
use rustok_grid_leptos::prelude::*;
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Badge, BadgeVariant, Select, SelectOption};

use crate::core::{
    CreateUserInputError, GraphqlUserViewModel, UserDirectoryAccess, graphql_user_view,
    prepare_create_user_input, selected_user_role, user_grid_columns, user_list_page,
    user_list_page_size, user_list_query_params, user_list_status,
};
use crate::i18n::{localized_auth_transport_error, t};
use crate::model::{UserAdminScope, UserCreationFailure, UserRoleChoice};
use crate::transport::{create_user, fetch_user_role_choices, fetch_users, user_creation_scope};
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

fn users_table_skeleton() -> impl IntoView {
    view! {
        <div>
            <div class="mb-4 grid gap-3 md:grid-cols-3">
                {(0..3)
                    .map(|_| view! { <div class="h-12 animate-pulse rounded-xl bg-muted"></div> })
                    .collect_view()}
            </div>
            <div class="space-y-3">
                {(0..6)
                    .map(|_| view! { <div class="h-10 animate-pulse rounded-lg bg-muted"></div> })
                    .collect_view()}
            </div>
            <div class="mt-4 flex items-center gap-3">
                <div class="h-9 w-24 animate-pulse rounded-lg bg-muted"></div>
                <div class="h-4 w-20 animate-pulse rounded bg-muted"></div>
                <div class="h-9 w-24 animate-pulse rounded-lg bg-muted"></div>
            </div>
        </div>
    }
}

#[derive(Clone)]
struct CreateUserIntent {
    scope: UserAdminScope,
    tenant: Option<String>,
    token: Option<String>,
    revision: u64,
    client_scope: ClientAuthScope,
    can_manage: bool,
}

pub(super) fn use_user_directory_access() -> Signal<UserDirectoryAccess> {
    let auth = use_auth();
    Signal::derive(move || {
        if !auth.client_scope().is_ready() {
            return UserDirectoryAccess::default();
        }
        auth.user().with(|user| {
            user.as_ref()
                .filter(|user| !user.email_verification_required)
                .map(|user| UserDirectoryAccess::from_permission_keys(&user.permissions))
                .unwrap_or_default()
        })
    })
}

#[component]
pub fn Users() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = StoredValue::new(route_context.locale);
    let access = use_user_directory_access();
    let auth = use_auth();
    let scope = Signal::derive(move || auth.client_scope());
    view! {
        <Show
            when=move || access.get().can_open()
            fallback=move || view! {
                <p role="alert" class="text-sm">
                    {locale.with_value(|locale| t(locale.as_deref(), "users.accessDenied",
                        "You do not have permission to view or create users in this workspace."))}
                </p>
            }
        >
            <For
                each=move || {
                    let active = scope.get();
                    active.is_ready().then_some(active).into_iter()
                }
                key=|active| active.generation
                children=move |_| view! { <UsersDirectory access=access /> }
            />
        </Show>
    }
}

#[component]
fn UsersDirectory(access: Signal<UserDirectoryAccess>) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = StoredValue::new(route_context.locale);
    let t_local =
        move |key: &str, fallback: &str| locale.with_value(|l| t(l.as_deref(), key, fallback));

    let auth = use_auth();
    let client_scope = Signal::derive(move || auth.client_scope());
    let token = use_token();
    let tenant = use_tenant();
    let navigate = use_navigate();
    let query = use_query_map();

    let initial_search = query.get_untracked().get("search").unwrap_or_default();
    let initial_role = query.get_untracked().get("role").unwrap_or_default();
    let initial_status = query.get_untracked().get("status").unwrap_or_default();
    let initial_status = user_list_status(&initial_status)
        .unwrap_or_default()
        .to_string();
    let initial_page = user_list_page(query.get_untracked().get("page").as_deref());
    let initial_size = user_list_page_size(query.get_untracked().get("perPage").as_deref());

    let (refresh_counter, set_refresh_counter) = signal(0u32);
    // Keep the bookmarked page until the owner supplies its real total.
    let pagination = RwSignal::new(GridPagination {
        page: initial_page,
        ..GridPagination::new(1, initial_size, 0)
    });
    let page_window = Memo::new(move |_| pagination.with(|p| (p.page, p.page_size)));
    let selection = RwSignal::new(RowSelection::new());

    let (search_query, set_search_query) = signal(initial_search.clone());
    let (role_filter, set_role_filter) = signal(initial_role.clone());
    let (status_filter, set_status_filter) = signal(initial_status.clone());

    let (debounced_search, set_debounced_search) = signal(initial_search);
    let debounce_search = use_debounce_fn(
        move || {
            let search = search_query.get_untracked();
            if search != debounced_search.get_untracked() {
                batch(move || {
                    pagination.update(|p| p.set_page(1));
                    selection.update(|s| s.clear());
                    set_debounced_search.set(search);
                });
            }
        },
        300.0,
    );
    Effect::new(move |_| {
        search_query.track();
        debounce_search();
    });

    let navigate_effect = navigate.clone();
    Effect::new(move |_| {
        let (page, size) = page_window.get();
        let params = user_list_query_params(
            debounced_search.get(),
            role_filter.get(),
            status_filter.get(),
            page,
            size,
        );

        let search_string = serde_urlencoded::to_string(params)
            .ok()
            .filter(|encoded| !encoded.is_empty())
            .map(|encoded| format!("?{}", encoded))
            .unwrap_or_default();

        navigate_effect(&format!("/users{}", search_string), Default::default());
    });

    // Only display a response belonging to the current non-secret request key.
    let list_key = Signal::derive(move || {
        let (page, size) = page_window.get();
        (
            client_scope.get().generation,
            access.get().can_list,
            refresh_counter.get(),
            page as i64,
            size as i64,
            debounced_search.get(),
            role_filter.get(),
            status_filter.get(),
        )
    });
    let users_resource = loaded_resource(
        move || (list_key.get(), token.get(), tenant.get()),
        move |(key, token_value, tenant_value)| async move {
            let result = if key.1 {
                fetch_users(
                    key.3,
                    key.4,
                    key.5.clone(),
                    key.6.clone(),
                    key.7.clone(),
                    token_value,
                    tenant_value,
                )
                .await
                .map(Some)
            } else {
                Ok(None)
            };
            (key, result)
        },
    );
    let current_users = Signal::derive(move || {
        let expected = list_key.get();
        users_resource
            .get()
            .filter(|(key, _)| *key == expected)
            .map(|(_, result)| result)
    });

    let refresh = Callback::new(move |_| set_refresh_counter.update(|value| *value += 1));

    let is_ru = locale.with_value(|l| l.as_deref().map(|s| s.starts_with("ru")).unwrap_or(false));
    let columns = StoredValue::new(locale.with_value(|l| user_grid_columns(l.as_deref())));
    let mut initial_filters = ColumnFilters::new();
    if !initial_role.trim().is_empty() {
        initial_filters.set("role", FilterValue::Text(initial_role));
    }
    if !initial_status.trim().is_empty() {
        initial_filters.set("status", FilterValue::Select(initial_status));
    }
    let filters = RwSignal::new(initial_filters);

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        let role = match new_filters.get("role") {
            Some(FilterValue::Text(role)) => role.trim().to_string(),
            _ => String::new(),
        };
        let status = match new_filters.get("status") {
            Some(FilterValue::Select(status)) => {
                user_list_status(status).unwrap_or_default().to_string()
            }
            _ => String::new(),
        };
        if role != role_filter.get_untracked() || status != status_filter.get_untracked() {
            batch(move || {
                pagination.update(|p| p.set_page(1));
                selection.update(|s| s.clear());
                set_role_filter.set(role);
                set_status_filter.set(status);
            });
        }
    });

    let navigate_click = navigate.clone();
    let on_row_click = Callback::new(move |item: GraphqlUserViewModel| {
        navigate_click(&item.detail_href, Default::default());
    });

    let cell_renderer = Callback::new(move |(item, col_id): (GraphqlUserViewModel, String)| {
        match col_id.as_str() {
            "email" => {
                let detail_href = item.detail_href.clone();
                let email = item.email.clone();
                view! {
                    <A href=detail_href>
                        <span class="text-primary hover:underline font-medium">
                            {email}
                        </span>
                    </A>
                }
                .into_any()
            }
            "name" => {
                let name = item.name.clone();
                view! {
                    <span class="text-foreground">{name}</span>
                }
                .into_any()
            }
            "role" => {
                let role = item.role.clone();
                view! {
                    <span class="text-xs font-mono uppercase bg-muted text-muted-foreground px-2 py-0.5 rounded">
                        {role}
                    </span>
                }
                .into_any()
            }
            "status" => {
                let is_active = item.is_active;
                let status = item.status.clone();
                view! {
                    <Badge variant=if is_active { BadgeVariant::Success } else { BadgeVariant::Default }>
                        {status}
                    </Badge>
                }
                .into_any()
            }
            "created_at" => {
                let created = item.created_at.clone();
                view! {
                    <span class="text-xs text-muted-foreground font-mono">
                        {created}
                    </span>
                }
                .into_any()
            }
            "actions" => {
                let detail_href = item.detail_href.clone();
                let view_label = if is_ru { "Просмотр" } else { "View" };
                view! {
                    <div class="flex items-center justify-end">
                        <A href=detail_href>
                            <span class="text-xs text-primary hover:underline font-medium px-2 py-1 rounded hover:bg-muted/50">
                                {view_label}
                            </span>
                        </A>
                    </div>
                }
                .into_any()
            }
            _ => ().into_any(),
        }
    });

    let (create_intent, set_create_intent) = signal(None::<CreateUserIntent>);
    let (create_revision, set_create_revision) = signal(0_u64);
    let (new_email, set_new_email) = signal(String::new());
    let (new_password, set_new_password) = signal(String::new());
    let (new_name, set_new_name) = signal(String::new());
    let (new_role, set_new_role) = signal(String::new());
    let (new_status, set_new_status) = signal(String::new());
    let (create_error, set_create_error) = signal(Option::<String>::None);
    let (is_creating, set_is_creating) = signal(false);
    let (create_unconfirmed, set_create_unconfirmed) = signal(false);
    let create_disabled = Signal::derive(move || is_creating.get() || create_unconfirmed.get());
    let (created, set_created) = signal(false);
    let (role_choices, set_role_choices) = signal(None::<Vec<UserRoleChoice>>);
    let (loading_choices, set_loading_choices) = signal(false);

    let is_current = move |intent: &CreateUserIntent| {
        create_intent.try_with_untracked(|draft| {
            draft
                .as_ref()
                .is_some_and(|draft| draft.revision == intent.revision)
        }) == Some(true)
            && client_scope.try_get_untracked() == Some(intent.client_scope)
            && access
                .try_get_untracked()
                .is_some_and(|access| access.can_create && access.can_manage == intent.can_manage)
            && token.try_get_untracked().as_ref() == Some(&intent.token)
            && tenant.try_get_untracked().as_ref() == Some(&intent.tenant)
    };
    let clear_draft = move || {
        set_new_password.set(String::new());
        set_new_email.set(String::new());
        set_new_name.set(String::new());
        set_new_role.set(String::new());
        set_new_status.set(String::new());
        set_create_error.set(None);
        set_create_unconfirmed.set(false);
        set_create_intent.set(None);
        set_is_creating.set(false);
        set_loading_choices.set(false);
        set_role_choices.set(None);
    };
    let close_create_modal = Callback::new(move |_| {
        if !is_creating.get_untracked() {
            if create_unconfirmed.get_untracked() && access.get_untracked().can_list {
                set_refresh_counter.update(|value| *value = value.wrapping_add(1));
            }
            clear_draft();
        }
    });

    Effect::new(move |_| {
        token.track();
        tenant.track();
        access.track();
        client_scope.track();
        if create_intent
            .get_untracked()
            .as_ref()
            .is_some_and(|intent| !is_current(intent))
        {
            clear_draft();
        }
    });

    let open_create_modal = Callback::new(move |_| {
        if create_intent.get_untracked().is_some() || is_creating.get_untracked() {
            return;
        }
        let access = access.get_untracked();
        let client_scope = client_scope.get_untracked();
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        if !access.can_create || !client_scope.is_ready() {
            return;
        }
        let Some(scope) = user_creation_scope(token_value.as_deref(), tenant_value.clone()) else {
            return;
        };
        let revision = create_revision.get_untracked().wrapping_add(1);
        set_create_revision.set(revision);
        let intent = CreateUserIntent {
            scope,
            revision,
            token: token_value,
            tenant: tenant_value,
            client_scope,
            can_manage: access.can_manage,
        };
        set_created.set(false);
        set_new_email.set(String::new());
        set_new_password.set(String::new());
        set_new_name.set(String::new());
        set_new_role.set(String::new());
        set_new_status.set(String::new());
        set_create_error.set(None);
        set_role_choices.set(None);
        set_loading_choices.set(intent.can_manage);
        set_create_intent.set(Some(intent.clone()));
        if !intent.can_manage {
            return;
        }

        spawn_local(async move {
            let choices = fetch_user_role_choices(
                intent.token.clone(),
                intent.tenant.clone(),
                intent.scope.clone(),
                None,
            )
            .await;
            if is_current(&intent) {
                set_role_choices.set(choices.ok());
                set_loading_choices.set(false);
            }
        });
    });

    let role_options = Signal::derive(move || {
        let mut options = vec![SelectOption::new(
            "",
            t_local("users.create.defaultRole", "Default (Customer)"),
        )];
        role_choices.with(|choices| {
            if let Some(choices) = choices {
                options.extend(choices.iter().map(|role| {
                    SelectOption::new(
                        role.id.to_string(),
                        format!("{} ({})", role.display_name, role.slug),
                    )
                }));
            }
        });
        options
    });

    let create_user_msg = StoredValue::new(t_local(
        "users.create.errorRequired",
        "Email and password are required.",
    ));
    let role_expired_message = StoredValue::new(t_local(
        "users.detail.roleSelectionExpired",
        "Role selection is unavailable. Reopen the editor and select again.",
    ));

    let create_user_action = Callback::new(move |_| {
        if create_disabled.try_get_untracked() != Some(false) {
            return;
        }
        let Some(intent) = create_intent.get_untracked() else {
            return;
        };
        if !is_current(&intent) {
            clear_draft();
            return;
        }
        let role_value = new_role.get_untracked();
        let role_target = if role_value.is_empty() {
            None
        } else {
            let selected = role_choices.with_untracked(|choices| {
                choices
                    .as_ref()
                    .and_then(|choices| selected_user_role(choices, &role_value))
            });
            let Some(selected) = selected else {
                set_create_error.set(Some(role_expired_message.get_value()));
                return;
            };
            Some(selected)
        };
        let input = match prepare_create_user_input(
            new_email.get_untracked(),
            new_password.get_untracked(),
            new_name.get_untracked(),
            role_target,
            if intent.can_manage {
                new_status.get_untracked()
            } else {
                String::new()
            },
        ) {
            Ok(input) => input,
            Err(CreateUserInputError::MissingCredentials) => {
                set_create_error.set(Some(create_user_msg.get_value()));
                return;
            }
        };

        set_is_creating.set(true);
        set_new_password.set(String::new());
        set_create_error.set(None);

        spawn_local(async move {
            if !is_current(&intent) {
                return;
            }
            let result = create_user(
                intent.token.clone(),
                intent.tenant.clone(),
                intent.scope.clone(),
                input,
            )
            .await;
            if !is_current(&intent) {
                return;
            }
            set_is_creating.set(false);
            match result {
                Ok(_) => {
                    clear_draft();
                    if access.get_untracked().can_list {
                        set_refresh_counter.update(|value| *value = value.wrapping_add(1));
                    }
                    set_created.set(true);
                }
                Err(
                    failure @ (UserCreationFailure::InvalidInput | UserCreationFailure::Rejected),
                ) => {
                    let message = match failure {
                        UserCreationFailure::InvalidInput => t_local(
                            "users.create.invalidInput",
                            "The server rejected the submitted data. Check the email, password, role and status.",
                        ),
                        _ => t_local(
                            "users.create.rejected",
                            "The server rejected this request. Check your access and role selection.",
                        ),
                    };
                    set_create_error.set(Some(message));
                    if !new_role.get_untracked().is_empty() {
                        set_new_role.set(String::new());
                        set_role_choices.set(None);
                        set_loading_choices.set(true);
                        let choices = fetch_user_role_choices(
                            intent.token.clone(),
                            intent.tenant.clone(),
                            intent.scope.clone(),
                            None,
                        )
                        .await;
                        if is_current(&intent) {
                            set_role_choices.set(choices.ok());
                            set_loading_choices.set(false);
                        }
                    }
                }
                Err(UserCreationFailure::Unconfirmed) => {
                    // A missing receipt cannot authorize a replay of account creation.
                    set_create_unconfirmed.set(true);
                    set_create_error.set(Some(if access.get_untracked().can_list {
                        t_local("users.create.unconfirmed", "User creation could not be confirmed. Close the form and check the refreshed user list before trying again.")
                    } else {
                        t_local("users.create.unconfirmedNoList", "User creation could not be confirmed. Close the form and ask an authorized operator to verify the account before trying again.")
                    }));
                }
            }
        });
    });

    view! {
        <section class="flex flex-1 flex-col p-4 md:px-6">
            <PageHeader
                title=t_local("users.title", "Users")
                subtitle=t_local("users.subtitle", "GraphQL API user management. View, create, and manage users.")
                eyebrow=t_local("app.nav.users", "Users")
                actions=view! {
                    <Show when=move || access.get().can_list>
                        <Button
                            on_click=refresh
                            class="border border-input bg-transparent text-foreground hover:bg-accent hover:text-accent-foreground"
                        >
                            {t_local("users.refresh", "Refresh")}
                        </Button>
                    </Show>
                    <Show when=move || access.get().can_create &&
                        token.with(|token| user_creation_scope(token.as_deref(), tenant.get()).is_some())>
                        <Button disabled=Signal::derive(move || create_intent.with(Option::is_some)) on_click=open_create_modal>
                            {t_local("users.create.button", "Create user")}
                        </Button>
                    </Show>
                }
                .into_any()
            />

            <Show when=move || created.get()>
                <p role="status" class="text-sm">{t_local("users.create.confirmed", "User created.")}</p>
            </Show>
            <Show when=move || !access.get().can_list>
                <p role="status" class="text-sm">
                    {t_local("users.listDenied", "You can create users, but you do not have access to the user list.")}
                </p>
            </Show>
            <Show when=move || access.get().can_list>
            <div class="rounded-xl border border-border bg-card p-6 shadow-sm">
                <h4 class="mb-4 text-lg font-semibold text-card-foreground">
                    {t_local("users.graphql.title", "GraphQL: users")}
                </h4>
                <div class="mb-4 w-full md:w-72">
                    <FormField name="search" id="users-directory-search">
                        <FormLabel>{t_local("users.filters.search", "Search")}</FormLabel>
                        <FormInput value=search_query on_input=move |value: String| set_search_query.set(value) placeholder=t_local("users.filters.searchPlaceholder", "Email or name") input_type="search" omit_initial_value=true autocomplete="off" />
                    </FormField>
                </div>
                <Suspense
                    fallback=move || view! { <div>{users_table_skeleton()}</div> }
                >
                    {move || match current_users.get() {
                        None => view! { <div>{users_table_skeleton()}</div> }.into_any(),
                        Some(Ok(None)) => ().into_any(),
                        Some(Ok(Some(response))) => {
                            let total_count = response.users.page_info.total_count;
                            let total = u64::try_from(total_count).unwrap_or_default();
                            if pagination.get_untracked().total != total
                                || pagination.get_untracked().page > pagination.get_untracked().total_pages()
                            {
                                pagination.update(|p| p.set_total(total));
                            }
                            let user_items = response
                                .users
                                .edges
                                .into_iter()
                                .map(|edge| {
                                    graphql_user_view(
                                        edge.node,
                                        t_local("users.placeholderDash", "—"),
                                    )
                                })
                                .collect::<Vec<_>>();
                            view! {
                                <div class="space-y-4">
                                    <Show when=move || !selection.get().is_empty()>
                                        <div class="flex items-center justify-between gap-3 px-4 py-2.5 rounded-xl border border-primary/20 bg-primary/5 text-sm">
                                            <span class="font-medium text-foreground">
                                                {move || format!("{} {} {}", selection.get().count(), if is_ru { "выбрано" } else { "selected" }, if is_ru { "пользователей" } else { "users" })}
                                            </span>
                                            <button
                                                type="button"
                                                class="h-6 px-2.5 rounded-lg text-xs text-muted-foreground hover:text-foreground transition border border-border bg-background"
                                                on:click=move |_| selection.update(|s| s.clear())
                                            >
                                                {if is_ru { "Снять выбор" } else { "Clear" }}
                                            </button>
                                        </div>
                                    </Show>
                                    <div class="flex flex-col md:flex-row gap-3 items-center justify-between">

                                        <div class="text-xs text-muted-foreground">
                                            {t_local("users.graphql.total", "Total users:")} " " {total_count}
                                        </div>
                                    </div>
                                    <DataGrid
                                        columns=columns.get_value()
                                        data=Signal::derive(move || user_items.clone())
                                        key_fn=|item: &GraphqlUserViewModel| item.id.clone()
                                        cell_renderer=cell_renderer
                                        is_loading=Signal::derive(move || current_users.get().is_none())
                                        empty_message=t_local("users.empty", "No users found").to_string()
                                        selection=selection
                                        pagination=pagination
                                        filters=filters
                                        on_filter_change=on_filters_change
                                        allow_infinite_scroll=false
                                        on_page_change=Callback::new(move |_: usize| selection.update(|s| s.clear()))
                                        on_page_size_change=Callback::new(move |_: usize| selection.update(|s| s.clear()))
                                        on_row_click=on_row_click
                                    />
                                </div>
                            }
                            .into_any()
                        }
                        Some(Err(kind)) => view! {
                            <div role="alert" class="rounded-xl bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                                <p>{t_local("users.loadError", "Failed to load users. Check API availability and access permissions.")}</p>
                                <p>{locale.with_value(|value| localized_auth_transport_error(value.as_deref(), kind))}</p>
                                <Button on_click=refresh>
                                    {t_local("users.refresh", "Refresh")}
                                </Button>
                            </div>
                        }
                        .into_any(),
                    }}
                </Suspense>
            </div>

            </Show>

            <crate::ui::invites::UserInvites />

            <Show when=move || create_intent.with(Option::is_some)>
                <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/40">
                    <div class="w-full max-w-md rounded-xl border border-border bg-card p-6 shadow-xl">
                        <h3 class="mb-4 text-lg font-semibold text-card-foreground">
                            {t_local("users.create.title", "Create new user")}
                        </h3>

                        <Show when=move || create_error.get().is_some()>
                            <div role="alert" class="mb-4 rounded-xl bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                                {move || create_error.get().unwrap_or_default()}
                            </div>
                        </Show>

                        <fieldset disabled=move || create_disabled.get() class="space-y-4">
                            <FormField name="email" id="create-user-email">
                                <FormLabel>{t_local("users.create.emailLabel", "Email")}</FormLabel>
                                <FormInput value=new_email on_input=move |value: String| set_new_email.set(value) placeholder="admin@rustok.io" input_type="email" autocomplete="off" omit_initial_value=true />
                            </FormField>
                            <FormField name="name" id="create-user-name">
                                <FormLabel>{t_local("users.create.nameLabel", "Full name")}</FormLabel>
                                <FormInput value=new_name on_input=move |value: String| set_new_name.set(value) placeholder="John Doe" autocomplete="off" omit_initial_value=true />
                            </FormField>
                            <FormField name="password" id="create-user-password">
                                <FormLabel>{t_local("users.create.passwordLabel", "Password")}</FormLabel>
                                <FormInput value=new_password on_input=move |value: String| set_new_password.set(value) placeholder="••••••••" input_type="password" autocomplete="new-password" />
                            </FormField>
                            <Show
                                when=move || access.get().can_manage
                                fallback=move || view! {
                                    <p class="text-xs text-muted-foreground">
                                        {t_local("users.create.defaultOnly", "The account will be created as an active Customer.")}
                                    </p>
                                }
                            >
                            <div class="space-y-2">
                                <label for="create-user-role" class="text-sm font-medium">
                                    {t_local("users.create.roleLabel", "Role (optional)")}
                                </label>
                                <Select id="create-user-role" options=role_options
                                    value=new_role set_value=set_new_role
                                    disabled=Signal::derive(move || create_disabled.get() || role_choices.with(|choices|
                                        choices.as_ref().is_none_or(Vec::is_empty)
                                    )) />
                                <Show when=move || loading_choices.get()>
                                    <p role="status" class="text-xs text-muted-foreground">
                                        {t_local("users.create.roleChoicesLoading", "Checking which roles you can grant...")}
                                    </p>
                                </Show>
                                <Show when=move || !loading_choices.get() && role_choices.with(Option::is_none)>
                                    <p role="status" class="text-xs text-muted-foreground">
                                        {t_local("users.create.roleChoicesUnavailable", "Role choices are unavailable. You can still request creation with the default role.")}
                                    </p>
                                </Show>
                                <Show when=move || role_choices.with(|choices| choices.as_ref().is_some_and(Vec::is_empty))>
                                    <p role="status" class="text-xs text-muted-foreground">
                                        {t_local("users.create.roleChoicesEmpty", "No explicit roles are available. You can still request creation with the default role.")}
                                    </p>
                                </Show>
                            </div>
                            <Show when=move || role_choices.with(Option::is_some)>
                                <FormField name="status" id="create-user-status">
                                    <FormLabel>{t_local("users.create.statusLabel", "Status (optional)")}</FormLabel>
                                    <FormInput value=new_status on_input=move |value: String| set_new_status.set(value) placeholder="ACTIVE, INACTIVE" />
                                </FormField>
                            </Show>
                            </Show>
                        </fieldset>

                        <div class="mt-6 flex gap-3">
                            <Button
                                on_click=create_user_action
                                disabled=create_disabled
                                class="flex-1"
                            >
                                {move || if is_creating.get() {
                                    t_local("users.create.creating", "Creating...")
                                } else {
                                    t_local("users.create.submit", "Create user")
                                }}
                            </Button>
                            <Button
                                on_click=close_create_modal
                                disabled=is_creating.into()
                                class="border border-input bg-transparent text-foreground hover:bg-accent hover:text-accent-foreground"
                            >
                                {move || if create_unconfirmed.get() {
                                    if access.get().can_list {
                                        t_local("users.create.closeAndRefresh", "Close and refresh")
                                    } else {
                                        t_local("users.create.close", "Close")
                                    }
                                } else {
                                    t_local("users.create.cancel", "Cancel")
                                }}
                            </Button>
                        </div>
                    </div>
                </div>
            </Show>
        </section>
    }
}
