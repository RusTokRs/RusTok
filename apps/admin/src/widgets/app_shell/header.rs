use leptos::ev::{KeyboardEvent, MouseEvent};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::NavigateOptions;
use leptos_router::components::A;
use leptos_router::hooks::{use_location, use_navigate};
use leptos_ui_routing::{mounted_href, unmounted_path};
use leptos_use::use_debounce_fn;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_transport::UiTransportPath;
use serde::{Deserialize, Serialize};

use crate::app::modules::module_shell_links;
use crate::app::providers::enabled_modules::use_enabled_modules;
use crate::features::auth::UserMenu;
use crate::shared::api::queries::ADMIN_GLOBAL_SEARCH_QUERY;
use crate::shared::api::request;
use crate::shared::ui::{LanguageToggle, ThemeModeToggle};
use crate::use_admin_locale;
use crate::widgets::app_shell::core::href_is_active;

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
        <header class="sticky top-0 z-30 flex h-16 shrink-0 items-center justify-between gap-2 border-b border-border bg-background px-4">
            <div class="flex min-w-0 items-center gap-2 text-sm text-muted-foreground">
                <button
                    type="button"
                    aria-label="Toggle sidebar"
                    title="Toggle sidebar"
                    class="hidden h-8 w-8 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring md:inline-flex"
                    on:click=move |_| set_sidebar_open.update(|open| *open = !*open)
                >
                    <SidebarToggleIcon sidebar_open=sidebar_open />
                </button>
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
                                view! { <A href=mounted_href(&href) attr:class="hover:text-foreground transition-colors">{label}</A> }.into_any()
                            } else {
                                view! { <span class="text-foreground">{label}</span> }.into_any()
                            };
                            view! {
                                <div class="flex items-center gap-2">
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

            <div class="flex shrink-0 items-center gap-2">
                <HeaderGlobalSearch />
                <LanguageToggle />
                <ThemeModeToggle />
                <UserMenu />
            </div>
        </header>
    }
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
    let navigate = use_navigate();

    let (query, set_query) = signal(String::new());
    let (debounced_query, set_debounced_query) = signal(String::new());
    let (results, set_results) = signal(Vec::<AdminGlobalSearchItem>::new());
    let (is_open, set_is_open) = signal(false);
    let (is_loading, set_is_loading) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);
    let request_seq = RwSignal::new(0_u64);

    let debounce_search = use_debounce_fn(
        move || set_debounced_query.set(query.get_untracked()),
        180.0,
    );

    Effect::new(move |_| {
        query.track();
        debounce_search();
    });

    Effect::new(move |_| {
        let search_value = debounced_query.get();
        let is_panel_open = is_open.get();
        let token_value = token.get();
        let tenant_value = tenant.get();

        if !is_panel_open || search_value.trim().len() < 2 {
            set_results.set(Vec::new());
            set_error.set(None);
            set_is_loading.set(false);
            return;
        }

        let current_request = request_seq.get_untracked() + 1;
        request_seq.set(current_request);
        set_is_loading.set(true);
        set_error.set(None);

        spawn_local(async move {
            let response = match selected_transport_path() {
                UiTransportPath::NativeServer => {
                    super::native_server_adapter::admin_global_search_native(
                        search_value.clone(),
                        8,
                        0,
                    )
                    .await
                    .map_err(|error| error.to_string())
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
                    .map_err(|error| error.to_string())
                }
            };

            if request_seq.get_untracked() != current_request {
                return;
            }

            match response {
                Ok(payload) => {
                    set_results.set(payload.items);
                    set_error.set(None);
                }
                Err(err) => {
                    set_results.set(Vec::new());
                    set_error.set(Some(format!("Global admin search failed: {err}")));
                }
            }

            set_is_loading.set(false);
        });
    });

    let navigate_open = navigate.clone();
    let open_full_search = Callback::new(move |_| {
        let href = build_search_fallback_href(query.get_untracked().as_str(), None);
        set_is_open.set(false);
        navigate_open(&href, NavigateOptions::default());
    });
    let navigate_results = navigate.clone();
    let navigate_to_result = Callback::new(move |href: String| {
        set_is_open.set(false);
        navigate_results(&href, NavigateOptions::default());
    });
    let navigate_keydown = navigate.clone();

    let on_keydown = move |ev: KeyboardEvent| match ev.key().as_str() {
        "Enter" => {
            ev.prevent_default();
            if let Some(first) = results.get_untracked().first().cloned() {
                let href = resolve_admin_href(&first, query.get_untracked().as_str());
                set_is_open.set(false);
                navigate_keydown(&href, NavigateOptions::default());
            } else if query.get_untracked().trim().len() >= 2 {
                open_full_search.run(());
            }
        }
        "Escape" => set_is_open.set(false),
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
                on:blur=move |_| set_is_open.set(false)
                on:input=move |ev| {
                    set_query.set(event_target_value(&ev));
                    set_is_open.set(true);
                }
                on:keydown=on_keydown
            />

            <Show
                when=move || {
                    is_open.get()
                        && query.get().trim().len() >= 2
                        && (is_loading.get()
                            || error.get().is_some()
                            || !results.get().is_empty()
                            || query.get().trim().len() >= 2)
                }
            >
                <div class="absolute right-0 top-11 z-50 w-[30rem] overflow-hidden rounded-xl border border-border bg-card shadow-xl">
                    <button
                        type="button"
                        class="flex w-full items-center justify-between border-b border-border px-4 py-3 text-left text-sm hover:bg-accent hover:text-accent-foreground"
                        on:mousedown=move |ev: MouseEvent| {
                            ev.prevent_default();
                            open_full_search.run(());
                        }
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
                            results
                                .get()
                                .into_iter()
                                .map(move |item| {
                                    let href = resolve_admin_href(&item, query.get_untracked().as_str());
                                    let on_select = Callback::new({
                                        let href = href.clone();
                                        move |_| navigate_to_result.run(href.clone())
                                    });
                                    view! {
                                        <HeaderGlobalSearchResultRow
                                            item=item
                                            href=href
                                            on_select=on_select
                                        />
                                    }
                                })
                                .collect_view()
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
    href: String,
    on_select: Callback<()>,
) -> impl IntoView {
    let subtitle = admin_result_subtitle(&item);

    view! {
        <a
            href=mounted_href(&href)
            class="flex w-full flex-col gap-1 border-t border-border px-4 py-3 text-left hover:bg-accent hover:text-accent-foreground"
            on:mousedown=move |ev: MouseEvent| {
                ev.prevent_default();
                on_select.run(());
            }
        >
            <div class="flex items-center justify-between gap-3">
                <span class="text-sm font-medium text-card-foreground">{item.title.clone()}</span>
                <span class="text-[11px] uppercase tracking-[0.16em] text-muted-foreground">
                    {format!("{} • {}", item.source_module, item.entity_type)}
                </span>
            </div>
            <p class="text-xs text-muted-foreground">{subtitle}</p>
            <div class="text-[11px] text-muted-foreground">{format!("score {:.3}", item.score)}</div>
        </a>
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

fn build_search_fallback_href(query: &str, item: Option<&AdminGlobalSearchItem>) -> String {
    let mut params: Vec<(&str, String)> = Vec::new();

    if !query.trim().is_empty() {
        params.push(("q", query.trim().to_string()));
    }

    if let Some(item) = item {
        params.push(("focusId", item.id.clone()));
        params.push(("entityType", item.entity_type.clone()));
        params.push(("sourceModule", item.source_module.clone()));
    }

    let encoded = serde_urlencoded::to_string(params)
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| format!("?{value}"))
        .unwrap_or_default();

    format!("/modules/search/playground{encoded}")
}

fn resolve_admin_href(item: &AdminGlobalSearchItem, query: &str) -> String {
    match item.entity_type.as_str() {
        "node" => {
            let module_slug = if item.source_module.trim().is_empty() {
                "content"
            } else {
                item.source_module.as_str()
            };
            format!("/modules/{module_slug}?id={}", item.id)
        }
        "product" => build_search_fallback_href(query, Some(item)),
        _ => build_search_fallback_href(query, Some(item)),
    }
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
