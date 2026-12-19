use leptos::ev::{KeyboardEvent, MouseEvent};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::NavigateOptions;
use leptos_router::components::A;
use leptos_router::hooks::{use_location, use_navigate};
use leptos_ui_routing::{mounted_href, unmounted_path};
use leptos_use::use_debounce_fn;
use rustok_auth_ui::model::ClientAuthScope;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_current_user, use_tenant, use_token};
use rustok_ui_transport::UiTransportPath;
use serde::{Deserialize, Serialize};

use crate::app::modules::{AdminPageLookup, lookup_page_for_route_segment, module_shell_links};
use crate::app::providers::enabled_modules::use_enabled_modules;
use crate::features::auth::UserMenu;
use crate::shared::api::queries::ADMIN_GLOBAL_SEARCH_QUERY;
use crate::shared::api::request;
use crate::shared::ui::{LanguageToggle, ThemeModeToggle};
use crate::use_admin_locale;
use crate::widgets::app_shell::core::href_is_active;
use rustok_ui_core::AdminQueryKey;

#[derive(Clone, PartialEq)]
struct Breadcrumb {
    label: String,
    href: Option<&'static str>,
}

#[derive(Clone, Debug, Deserialize)]
struct AdminGlobalSearchResponse {
    #[serde(rename = "adminGlobalSearch")]
    admin_global_search: AdminGlobalSearchPayload,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdminGlobalSearchPayload {
    pub items: Vec<AdminGlobalSearchItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdminGlobalSearchItem {
    pub id: String,
    #[serde(rename = "entityType")]
    pub entity_type: String,
    #[serde(rename = "sourceModule")]
    pub source_module: String,
    pub title: String,
    pub snippet: Option<String>,
    pub score: f64,
    pub locale: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    pub payload: String,
}

#[derive(Clone, Debug, Serialize)]
struct AdminGlobalSearchVariables {
    input: AdminGlobalSearchInput,
}

#[derive(Clone, Debug, Serialize)]
struct AdminGlobalSearchInput {
    query: String,
    limit: i32,
    offset: i32,
}

fn selected_transport_path() -> UiTransportPath {
    if cfg!(all(target_arch = "wasm32", not(feature = "hydrate"))) {
        UiTransportPath::Graphql
    } else {
        UiTransportPath::NativeServer
    }
}

#[component]
pub fn Header(
    #[prop(into)] sidebar_open: Signal<bool>,
    set_sidebar_open: WriteSignal<bool>,
) -> impl IntoView {
    let i18n = use_admin_locale();
    let location = use_location();

    let enabled_modules = use_enabled_modules();
    let current_user = use_current_user();
    let auth = use_auth();
    // The standalone SSR host uses GraphQL and serves no hydration scripts.
    // Keep the interactive autocomplete for CSR and embedded hydration.
    let scriptless =
        cfg!(feature = "ssr") && use_context::<UiTransportPath>() == Some(UiTransportPath::Graphql);
    let breadcrumbs = Memo::new(move |_| {
        resolve_breadcrumbs(
            unmounted_path(&location.pathname.get()),
            i18n,
            &enabled_modules.get(),
        )
    });

    Effect::new(move |_| {
        let title = format!(
            "{} - {}",
            i18n.translate("app.brand.title"),
            breadcrumbs
                .with(|crumbs| crumbs.last().map(|crumb| crumb.label.clone()))
                .unwrap_or_default()
        );
        set_document_title(&title);
    });

    view! {
        <header class="sticky top-0 z-30 flex min-h-16 shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border bg-background px-4 py-2 md:h-16 md:flex-nowrap md:py-0">
            <div class="flex min-w-0 items-center gap-2 text-sm text-muted-foreground">
                <SidebarToggle sidebar_open=sidebar_open set_sidebar_open=set_sidebar_open />
                <A href=mounted_href("/dashboard") attr:class="flex items-center gap-2 font-medium text-foreground md:hidden">
                    <span class="flex h-7 w-7 items-center justify-center rounded-md bg-primary text-xs font-semibold text-primary-foreground">"R"</span>
                    <span>{move || i18n.translate("app.brand.title").to_string()}</span>
                </A>
                <span class="hidden h-4 w-px bg-border md:block"></span>
                {move || {
                    let crumbs = breadcrumbs.get();
                    let last_index = crumbs.len().saturating_sub(1);
                    crumbs
                        .into_iter()
                        .enumerate()
                        .map(|(index, crumb)| {
                            let label = crumb.label;
                            let is_last = index == last_index;
                            let content = if let Some(href) = crumb.href {
                                view! { <A href=mounted_href(href) attr:class="hover:text-foreground transition-colors">{label}</A> }.into_any()
                            } else {
                                view! { <span class="text-foreground">{label}</span> }.into_any()
                            };
                            view! {
                                <div class="hidden items-center gap-2 md:flex">
                                    {content}
                                    <Show when=move || !is_last>
                                        <span>"/"</span>
                                    </Show>
                                </div>
                            }
                        })
                        .collect_view()
                }}
            </div>

            <div class="flex min-w-0 flex-wrap items-center gap-2 md:shrink-0 md:flex-nowrap">
                <Show when=move || {
                    auth.client_scope().is_ready()
                        && current_user.with(|user| user.as_ref().is_some_and(|user| {
                            search_permission_granted(&user.permissions)
                        }))
                        && search_route_available(&enabled_modules.get())
                }>
                    {if scriptless {
                        view! {
                            <A href=mounted_href("/modules/search")
                                attr:class="text-sm font-medium text-primary underline"
                                attr:title=move || i18n.translate("app.search.standaloneUnavailable")>
                                {move || i18n.translate("app.search.workspace")}
                            </A>
                        }.into_any()
                    } else {
                        view! { <HeaderGlobalSearch /> }.into_any()
                    }}
                </Show>
                <LanguageToggle />
                <ThemeModeToggle />
                <UserMenu />
            </div>
        </header>
    }
}

#[component]
fn SidebarToggle(sidebar_open: Signal<bool>, set_sidebar_open: WriteSignal<bool>) -> impl IntoView {
    let i18n = use_admin_locale();
    let class = "hidden h-8 w-8 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring md:inline-flex";
    #[cfg(feature = "ssr")]
    if crate::app::preferences::standalone_document() {
        let value = if sidebar_open.get_untracked() {
            "hidden"
        } else {
            "visible"
        };
        return view! {
            <form method="post" action=crate::app::preferences::PREFERENCES_PATH>
                <crate::shared::ui::PreferenceFields preference="sidebar" />
                <button type="submit" name="value" value=value class=class
                    aria-label=move || i18n.translate("app.nav.toggleSidebar")
                    title=move || i18n.translate("app.nav.toggleSidebar")>
                    <SidebarToggleIcon sidebar_open=sidebar_open />
                </button>
            </form>
        }
        .into_any();
    }
    view! {
        <button type="button" class=class
            aria-label=move || i18n.translate("app.nav.toggleSidebar")
            title=move || i18n.translate("app.nav.toggleSidebar")
            on:click=move |_| set_sidebar_open.update(|open| *open = !*open)>
            <SidebarToggleIcon sidebar_open=sidebar_open />
        </button>
    }
    .into_any()
}

#[component]
fn SidebarToggleIcon(#[prop(into)] sidebar_open: Signal<bool>) -> impl IntoView {
    view! {
        <svg
            class="h-4 w-4"
            fill="none"
            viewBox="0 0 24 24"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
        >
            <rect x="3" y="4" width="18" height="16" rx="2" />
            <path d="M9 4v16" />
            {move || {
                if sidebar_open.get() {
                    view! { <path d="M16 9l-3 3 3 3" /> }.into_any()
                } else {
                    view! { <path d="M13 9l3 3-3 3" /> }.into_any()
                }
            }}
        </svg>
    }
}

#[component]
fn HeaderGlobalSearch() -> impl IntoView {
    let i18n = use_admin_locale();
    let token = use_token();
    let tenant = use_tenant();
    let auth = use_auth();
    let transport_path = use_context::<UiTransportPath>().unwrap_or_else(selected_transport_path);
    let navigate = use_navigate();
    let enabled_modules = use_enabled_modules();

    let (query, set_query) = signal(String::new());
    let (debounced_query, set_debounced_query) = signal(String::new());
    let (is_open, set_is_open) = signal(false);
    let request_seq = RwSignal::new(0_u64);
    let completed = RwSignal::new(
        None::<(
            u64,
            ClientAuthScope,
            String,
            Result<Vec<AdminGlobalSearchItem>, ()>,
        )>,
    );

    // Display and keyboard navigation consume only a result for the current
    // input and verified auth scope, even before an Effect has rerun.
    let read_auth = auth.clone();
    let current_read = Signal::derive(move || {
        let scope = read_auth.client_scope();
        let current_query = query.get();
        completed
            .get()
            .and_then(|(seq, submitted_scope, submitted_query, result)| {
                search_response_is_current(
                    Some(request_seq.get()),
                    seq,
                    is_open.get(),
                    scope,
                    submitted_scope,
                    &current_query,
                    &submitted_query,
                )
                .then_some((seq, submitted_scope, submitted_query, result))
            })
    });
    let results = Signal::derive(move || {
        current_read
            .get()
            .and_then(|(_, _, _, result)| result.ok())
            .unwrap_or_default()
    });
    let error = Signal::derive(move || {
        current_read
            .get()
            .and_then(|(_, _, _, result)| result.err())
            .map(|()| i18n.translate("errors.unknown"))
    });
    let loading_auth = auth.clone();
    let is_loading = Signal::derive(move || {
        is_open.get()
            && query.get().trim().len() >= 2
            && loading_auth.client_scope().is_ready()
            && current_read.get().is_none()
    });

    // Invalidate synchronously on close/edit: an already queued response must
    // not become valid again if the same text is re-entered or reopened.
    let close_search = move || {
        request_seq.update(|seq| *seq = seq.wrapping_add(1));
        set_is_open.set(false);
    };

    let debounce_search = use_debounce_fn(
        move || {
            if let Some(value) = query.try_get_untracked() {
                drop(set_debounced_query.try_set(value));
            }
        },
        180.0,
    );

    Effect::new(move |_| {
        query.track();
        debounce_search();
    });

    let effect_auth = auth.clone();
    Effect::new(move |_| {
        let raw_query = query.get();
        let search_value = debounced_query.get();
        let is_panel_open = is_open.get();
        let scope = effect_auth.client_scope();
        let token_value = token.get();
        let tenant_value = tenant.get();

        // Advance even on early return, not only when a new request starts.
        let current_request = request_seq.get_untracked().wrapping_add(1);
        request_seq.set(current_request);
        completed.set(None);
        if !is_panel_open
            || raw_query != search_value
            || search_value.trim().len() < 2
            || !scope.is_ready()
            || token_value.as_deref().is_none_or(str::is_empty)
            || tenant_value.as_deref().is_none_or(str::is_empty)
        {
            return;
        }

        let response_auth = effect_auth.clone();
        spawn_local(async move {
            let response = match transport_path {
                UiTransportPath::NativeServer => {
                    super::native_server_adapter::admin_global_search_native(
                        search_value.clone(),
                        8,
                        0,
                    )
                    .await
                    .map_err(|_| ())
                }
                UiTransportPath::Graphql => {
                    request::<AdminGlobalSearchVariables, AdminGlobalSearchResponse>(
                        ADMIN_GLOBAL_SEARCH_QUERY,
                        AdminGlobalSearchVariables {
                            input: AdminGlobalSearchInput {
                                query: search_value.clone(),
                                limit: 8,
                                offset: 0,
                            },
                        },
                        token_value,
                        tenant_value,
                    )
                    .await
                    .map(|payload| payload.admin_global_search)
                    .map_err(|_| ())
                }
            };

            let Some(current_query) = query.try_get_untracked() else {
                return;
            };
            if !search_response_is_current(
                request_seq.try_get_untracked(),
                current_request,
                is_open.try_get_untracked() == Some(true),
                response_auth.client_scope_untracked(),
                scope,
                &current_query,
                &search_value,
            ) {
                return;
            }

            if response.is_err() {
                tracing::warn!("admin global search read failed");
            }
            drop(completed.try_set(Some((
                current_request,
                scope,
                search_value,
                response.map(|payload| payload.items),
            ))));
        });
    });

    let navigate_open = navigate.clone();
    let full_search_auth = auth.clone();
    let open_full_search = Callback::new(move |_| {
        let Some(current_query) = query.try_get_untracked() else {
            return;
        };
        if is_open.try_get_untracked() != Some(true)
            || !full_search_auth.client_scope_untracked().is_ready()
            || !enabled_modules
                .try_get_untracked()
                .is_some_and(|modules| search_route_available(&modules))
            || current_query.trim().len() < 2
        {
            return;
        }
        let href = build_search_fallback_href(&current_query);
        close_search();
        navigate_open(&href, NavigateOptions::default());
    });
    let selection_auth = auth.clone();
    let navigate_to_result = Callback::new(
        move |(item, seq, scope, submitted_query): (
            AdminGlobalSearchItem,
            u64,
            ClientAuthScope,
            String,
        )| {
            let Some(current_query) = query.try_get_untracked() else {
                return;
            };
            if !search_response_is_current(
                request_seq.try_get_untracked(),
                seq,
                is_open.try_get_untracked() == Some(true),
                selection_auth.client_scope_untracked(),
                scope,
                &current_query,
                &submitted_query,
            ) {
                return;
            }
            let Some(enabled) = enabled_modules.try_get_untracked() else {
                return;
            };
            if !search_route_available(&enabled) {
                return;
            }
            let href = resolve_admin_href(&item, &submitted_query, |segment| {
                matches!(
                    lookup_page_for_route_segment(segment, Some(&enabled)),
                    AdminPageLookup::Found(_)
                )
            });
            close_search();
            navigate(&href, NavigateOptions::default());
        },
    );

    let on_keydown = move |ev: KeyboardEvent| match ev.key().as_str() {
        "Enter" => {
            ev.prevent_default();
            if let Some((seq, scope, submitted_query, Ok(items))) = current_read.get_untracked() {
                if let Some(first) = items.first() {
                    navigate_to_result.run((first.clone(), seq, scope, submitted_query));
                    return;
                }
            }
            open_full_search.run(());
        }
        "Escape" => close_search(),
        _ => {}
    };

    view! {
        <div class="relative hidden lg:block">
            <input
                type="search"
                prop:value=query
                placeholder=move || i18n.translate("app.search.placeholder").to_string()
                class="h-9 w-72 rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground shadow-sm transition-colors placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring xl:w-96"
                on:focus=move |_| set_is_open.set(true)
                on:blur=move |_| close_search()
                on:input=move |ev| {
                    request_seq.update(|seq| *seq = seq.wrapping_add(1));
                    set_query.set(event_target_value(&ev));
                    set_is_open.set(true);
                }
                on:keydown=on_keydown
            />

            <Show
                when=move || {
                    is_open.get()
                        && query.get().trim().len() >= 2
                        && auth.client_scope().is_ready()
                }
            >
                <div class="absolute right-0 top-11 z-50 w-[30rem] overflow-hidden rounded-xl border border-border bg-card shadow-xl">
                    <button
                        type="button"
                        class="flex w-full items-center justify-between border-b border-border px-4 py-3 text-left text-sm hover:bg-accent hover:text-accent-foreground"
                        on:mousedown=move |ev: MouseEvent| {
                            if ev.button() == 0 {
                                ev.prevent_default();
                            }
                        }
                        on:click=move |_| open_full_search.run(())
                    >
                        <span class="font-medium text-card-foreground">{i18n.translate("app.search.openFull")}</span>
                        <span class="text-xs text-muted-foreground">{move || query.get()}</span>
                    </button>

                    <div class="max-h-[24rem] overflow-y-auto">
                        <Show when=move || is_loading.get()>
                            <div class="px-4 py-3 text-sm text-muted-foreground">
                                {i18n.translate("app.search.loading")}
                            </div>
                        </Show>

                        <Show when=move || error.get().is_some()>
                            {move || {
                                error
                                    .get()
                                    .map(|message| {
                                        view! {
                                            <div class="border-t border-border px-4 py-3 text-sm text-destructive">
                                                {message}
                                            </div>
                                        }
                                    })
                            }}
                        </Show>

                        <Show when=move || !is_loading.get() && error.get().is_none() && results.get().is_empty()>
                            <div class="border-t border-border px-4 py-4">
                                <div class="text-sm font-medium text-card-foreground">
                                    {i18n.translate("app.search.noResults")}
                                </div>
                                <p class="mt-1 text-xs text-muted-foreground">
                                    {i18n.translate("app.search.noResultsBody")}
                                </p>
                            </div>
                        </Show>

                        {move || {
                            // Bind each action to its admitted response, not the
                            // scope or query that happens to exist when it is clicked.
                            current_read.get().into_iter().flat_map(
                                |(seq, scope, submitted_query, result)| {
                                    result.unwrap_or_default().into_iter().map(move |item| {
                                        let selected_item = item.clone();
                                        let submitted_query = submitted_query.clone();
                                        let on_select = Callback::new(move |_| {
                                            navigate_to_result.run((selected_item.clone(), seq, scope, submitted_query.clone()));
                                        });
                                        view! { <HeaderGlobalSearchResultRow item=item on_select=on_select /> }
                                    })
                                },
                            ).collect_view()
                        }}
                    </div>
                </div>
            </Show>
        </div>
    }
}

#[component]
fn HeaderGlobalSearchResultRow(
    item: AdminGlobalSearchItem,
    on_select: Callback<()>,
) -> impl IntoView {
    let subtitle = admin_result_subtitle(&item);

    view! {
        <button
            type="button"
            class="flex w-full flex-col gap-1 border-t border-border px-4 py-3 text-left hover:bg-accent hover:text-accent-foreground"
            on:mousedown=move |ev: MouseEvent| {
                if ev.button() == 0 {
                    ev.prevent_default();
                }
            }
            on:click=move |_| on_select.run(())
        >
            <span class="flex items-center justify-between gap-3">
                <span class="text-sm font-medium text-card-foreground">{item.title.clone()}</span>
                <span class="text-[11px] uppercase tracking-[0.16em] text-muted-foreground">
                    {format!("{} • {}", item.source_module, item.entity_type)}
                </span>
            </span>
            <span class="text-xs text-muted-foreground">{subtitle}</span>
            <span class="text-[11px] text-muted-foreground">{format!("score {:.3}", item.score)}</span>
        </button>
    }
}

fn resolve_breadcrumbs(
    pathname: &str,
    i18n: crate::AdminLocaleContext,
    enabled: &std::collections::HashSet<String>,
) -> Vec<Breadcrumb> {
    if let Some(link) = module_shell_links()
        .iter()
        .filter(|link| {
            enabled.contains(link.module_slug) && href_is_active(pathname, None, link.href)
        })
        .max_by_key(|link| link.href.len())
    {
        let locale = i18n.current();
        let mut breadcrumbs = vec![Breadcrumb {
            label: (link.translate)(Some(locale.as_str()), link.label_key, link.label),
            href: Some(link.href),
        }];
        if pathname != link.href
            && let Some(key) = link.detail_label_key
        {
            breadcrumbs.push(Breadcrumb {
                label: (link.translate)(Some(locale.as_str()), key, link.label),
                href: None,
            });
        }
        return breadcrumbs;
    }

    let (href, label_key) = match pathname {
        "/modules" => ("/modules", "app.nav.modules"),
        _ if href_is_active(pathname, None, "/modules/search") => {
            ("/modules/search", "app.nav.search")
        }
        _ => ("/dashboard", "app.nav.dashboard"),
    };
    vec![Breadcrumb {
        label: i18n.translate(label_key),
        href: Some(href),
    }]
}

fn search_permission_granted(permission_keys: &[String]) -> bool {
    use rustok_api::{Permission, has_effective_permission};
    let permissions = permission_keys
        .iter()
        .filter_map(|key| key.parse::<Permission>().ok())
        .collect::<Vec<_>>();
    has_effective_permission(&permissions, &Permission::SETTINGS_READ)
}

fn search_route_available(enabled: &std::collections::HashSet<String>) -> bool {
    matches!(
        lookup_page_for_route_segment("search", Some(enabled)),
        AdminPageLookup::Found(_)
    )
}

fn build_search_fallback_href(query: &str) -> String {
    let encoded = serde_urlencoded::to_string([(AdminQueryKey::Query.as_str(), query.trim())])
        .expect("encoding a string query cannot fail");
    format!("/modules/search/playground?{encoded}")
}

// Only map result types whose owning Leptos page has a verified selection
// contract. Unknown or unmounted targets stay on the search playground.
fn resolve_admin_href(
    item: &AdminGlobalSearchItem,
    query: &str,
    available: impl Fn(&str) -> bool,
) -> String {
    use AdminQueryKey::*;
    let target = match (item.entity_type.as_str(), item.source_module.as_str()) {
        ("product", "product" | "rustok-product" | "catalog") => Some(("product", ProductId)),
        ("blog_post" | "node", "blog" | "rustok-blog") => Some(("blog", PostId)),
        ("node", "pages" | "rustok-pages") => Some(("pages", PageId)),
        ("forum_category", "forum" | "rustok-forum") => Some(("forum", CategoryId)),
        ("forum_topic", "forum" | "rustok-forum") => Some(("forum", TopicId)),
        _ => None,
    };
    if let Some((segment, key)) = target
        && available(segment)
        && let Ok(id) = uuid::Uuid::parse_str(&item.id)
        && !id.is_nil()
    {
        let encoded = serde_urlencoded::to_string([(key.as_str(), id.to_string())])
            .expect("encoding a UUID query cannot fail");
        return format!("/modules/{segment}?{encoded}");
    }
    build_search_fallback_href(query)
}

fn admin_result_subtitle(item: &AdminGlobalSearchItem) -> String {
    item.snippet
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            let mut segments = vec![item.source_module.clone(), item.entity_type.clone()];
            if let Some(locale) = item.locale.clone().filter(|value| !value.trim().is_empty()) {
                segments.push(locale);
            }
            if !item.payload.trim().is_empty() {
                segments.push("indexed payload ready".to_string());
            }
            segments.join(" • ")
        })
}

fn search_response_is_current(
    current_seq: Option<u64>,
    submitted_seq: u64,
    panel_open: bool,
    current_scope: ClientAuthScope,
    submitted_scope: ClientAuthScope,
    current_query: &str,
    submitted_query: &str,
) -> bool {
    panel_open
        && current_seq == Some(submitted_seq)
        && current_scope.is_ready()
        && current_scope == submitted_scope
        && current_query == submitted_query
}

#[cfg(test)]
mod search_lifecycle_tests {
    use super::*;

    fn item(entity_type: &str, source_module: &str, id: &str) -> AdminGlobalSearchItem {
        AdminGlobalSearchItem {
            id: id.into(),
            entity_type: entity_type.into(),
            source_module: source_module.into(),
            title: String::new(),
            snippet: None,
            score: 0.0,
            locale: None,
            url: None,
            payload: String::new(),
        }
    }

    #[test]
    fn global_search_requires_the_owner_read_permission() {
        assert!(!search_permission_granted(&[]));
        assert!(!search_permission_granted(&[
            "users:read".into(),
            "invalid".into()
        ]));
        assert!(search_permission_granted(&["settings:read".into()]));
        assert!(search_permission_granted(&["settings:manage".into()]));
    }

    #[test]
    fn search_navigation_uses_owner_selectors_not_legacy_ids() {
        let id = "550e8400-e29b-41d4-a716-446655440000";
        for (kind, source, segment, key) in [
            ("product", "product", "product", "product_id"),
            ("blog_post", "blog", "blog", "post_id"),
            ("node", "rustok-pages", "pages", "page_id"),
            ("forum_category", "forum", "forum", "category_id"),
            ("forum_topic", "rustok-forum", "forum", "topic_id"),
        ] {
            let href = resolve_admin_href(&item(kind, source, id), "book", |_| true);
            assert_eq!(href, format!("/modules/{segment}?{key}={id}"));
            let (_, encoded) = href.split_once('?').unwrap();
            let query = serde_urlencoded::from_str(encoded).unwrap();
            assert_eq!(
                rustok_ui_core::sanitize_admin_route_query(Some(segment), None, &query),
                query
            );
        }
    }

    #[test]
    fn search_navigation_falls_back_for_unavailable_or_unverified_targets() {
        let id = "550e8400-e29b-41d4-a716-446655440000";
        let fallback = "/modules/search/playground?q=a%26b";
        for entry in [
            item("node", "../../admin", id),
            item("forum_reply", "forum", id),
            item("node", "pages", "invalid"),
            item("node", "pages", "00000000-0000-0000-0000-000000000000"),
        ] {
            assert_eq!(resolve_admin_href(&entry, "a&b", |_| true), fallback);
        }
        assert_eq!(
            resolve_admin_href(&item("node", "pages", id), "a&b", |_| false),
            fallback
        );
    }

    #[test]
    fn search_completion_requires_live_request_panel_scope_and_input() {
        let ready = ClientAuthScope::new(true);
        assert!(search_response_is_current(
            Some(2),
            2,
            true,
            ready,
            ready,
            "book",
            "book"
        ));
        assert!(!search_response_is_current(
            None, 2, true, ready, ready, "book", "book"
        ));
        // A retained row from a closed/reopened panel cannot navigate even
        // when the new query and authenticated scope are identical.
        assert!(!search_response_is_current(
            Some(3),
            2,
            true,
            ready,
            ready,
            "book",
            "book"
        ));
        assert!(!search_response_is_current(
            Some(2),
            2,
            false,
            ready,
            ready,
            "book",
            "book"
        ));
        assert!(!search_response_is_current(
            Some(2),
            2,
            true,
            ready,
            ready,
            "books",
            "book"
        ));
        assert!(!search_response_is_current(
            Some(2),
            2,
            true,
            ClientAuthScope::new(false),
            ready,
            "book",
            "book"
        ));
        let mut other = ready;
        other.generation += 1;
        assert!(!search_response_is_current(
            Some(2),
            2,
            true,
            other,
            ready,
            "book",
            "book"
        ));
    }
}

fn set_document_title(_title: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(window) = web_sys::window() {
            if let Some(document) = window.document() {
                document.set_title(_title);
            }
        }
    }
}
