mod core;

use self::core::{
    admitted_default_scope, available_search_scopes, build_header_links, build_language_links,
};
use leptos::prelude::*;
use rustok_ui_core::UiRouteContext;

#[component]
fn HeaderSearchInput(locale: String) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>();
    let route_segment = route_context
        .as_ref()
        .and_then(|ctx| ctx.route_segment.as_deref());
    let enabled = crate::shared::context::enabled_modules::use_enabled_modules().get_untracked();
    let scopes = available_search_scopes(&enabled);
    let default_scope = admitted_default_scope(route_segment, &scopes);
    let search_action_url = route_context
        .as_ref()
        .map(|route| route.module_route_base("search"))
        .unwrap_or_else(|| build_header_links(&locale).1);
    let scope_label = crate::shared::local::message(&locale, "header.search.scope");
    let search_label = crate::shared::local::message(&locale, "header.search.submit");
    let placeholder = crate::shared::local::message(&locale, "header.search.placeholder");

    // The document host renders without a whole-page WASM runtime. Use native
    // GET controls so choosing a scope and submitting works before hydration too.
    view! {
        <div class="relative flex min-w-0 w-full items-center lg:flex-1 lg:max-w-md">
            <form method="get" action=search_action_url class="flex items-center w-full rounded-xl border border-border/70 bg-secondary/40 focus-within:border-primary/50 shadow-xs">
                <select name="source_modules" aria-label=scope_label class="min-w-0 max-w-24 rounded-lg bg-transparent px-2 py-1 text-xs font-semibold text-foreground">
                    {scopes.into_iter().map(|scope| {
                        let label = crate::shared::local::message(&locale, scope.label_key());
                        view! {
                            <option value=scope.source_module().unwrap_or("") selected=scope == default_scope>{label}</option>
                        }
                    }).collect_view()}
                </select>
                <input type="search" name="q" aria-label=search_label.clone()
                    class="w-full min-w-0 bg-transparent px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground focus:outline-none"
                    placeholder=placeholder />
                <button type="submit" aria-label=search_label class="pr-2.5 pl-1 text-muted-foreground hover:text-primary shrink-0">
                    <svg aria-hidden="true" class="h-3.5 w-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round">
                        <circle cx="11" cy="11" r="8" />
                        <line x1="21" y1="21" x2="16.65" y2="16.65" />
                    </svg>
                </button>
            </form>
        </div>
    }
}

#[component]
pub fn Header(
    locale: String,
    nav_home: String,
    nav_catalog: String,
    nav_about: String,
    nav_language: String,
    cta_primary: String,
    catalog_href: Option<String>,
    search_available: bool,
    navigation_views: Vec<AnyView>,
    #[prop(optional)] action_views: Vec<AnyView>,
) -> impl IntoView {
    let section_shortcuts =
        use_context::<crate::widgets::section_navigation::SectionShortcuts>().unwrap_or_default();
    let (home_href, _) = build_header_links(&locale);
    #[cfg(feature = "ssr")]
    let home_href = if crate::locale_urls::bare_navigation() {
        "/".to_string()
    } else {
        home_href
    };
    let about_href = format!("{home_href}#about");
    let nav_catalog_href = catalog_href.clone();
    let nav_menu = crate::shared::local::message(&locale, "nav.menu");
    #[cfg(feature = "ssr")]
    let policy = use_context::<axum::http::request::Parts>().and_then(|parts| {
        parts
            .extensions
            .get::<rustok_api::SiteLocaleAdmission>()
            .cloned()
    });
    // The host's existing locale policy is the sole source of links. No
    // policy (e.g. rendering a standalone preview) or only one language means no menu.
    #[cfg(feature = "ssr")]
    let language_links =
        build_language_links(policy.iter().flat_map(|policy| policy.enabled_locales()));
    #[cfg(not(feature = "ssr"))]
    let language_links = build_language_links([]);
    #[cfg(feature = "ssr")]
    let section_links = use_context::<crate::SectionDocumentLinks>();
    let language_links = language_links
        .into_iter()
        .map(|link| {
            #[cfg(feature = "ssr")]
            let href = section_links.as_ref().and_then(|routes| routes.language_path(&link.locale))
                .map(str::to_owned).unwrap_or(link.href);
            #[cfg(feature = "ssr")]
            let href = if crate::locale_urls::current().is_some() {
                rustok_ui_core::apply_ui_query_pairs(
                    &href, &[(crate::locale_urls::PICKER_QUERY, Some("1".to_string()))],
                )
            } else { href };
            #[cfg(not(feature = "ssr"))]
            let href = link.href;
            view! {
                <li>
                    <a class="flex items-center gap-2 rounded-lg px-2.5 py-1.5 text-xs font-medium text-popover-foreground hover:bg-accent hover:text-accent-foreground transition-colors"
                        href=href hreflang=link.locale.clone() lang=link.locale>
                        {link.label}
                    </a>
                </li>
            }
        })
        .collect_view();
    let has_languages = !language_links.is_empty();
    let navigation = if navigation_views.is_empty() {
        view! {
            <nav class="flex flex-wrap items-center gap-1" aria-label=nav_menu.clone()>
                <a class="rounded-xl px-3.5 py-1.5 text-sm font-medium text-muted-foreground hover:text-foreground hover:bg-secondary/70 transition-all duration-200" href=home_href.clone()>{nav_home}</a>
                {nav_catalog_href.map(|href| view! {
                    <a class="rounded-xl px-3.5 py-1.5 text-sm font-medium text-muted-foreground hover:text-foreground hover:bg-secondary/70" href=href>{nav_catalog}</a>
                })}
                {section_shortcuts.0.into_iter().map(crate::widgets::section_navigation::header_section_link).collect_view()}
                <a class="rounded-xl px-3.5 py-1.5 text-sm font-medium text-muted-foreground hover:text-foreground hover:bg-secondary/70 transition-all duration-200" href=about_href>{nav_about}</a>
            </nav>
        }
        .into_any()
    } else {
        view! {
            <div class="contents">{navigation_views}</div>
        }
        .into_any()
    };

    view! {
        <header class="lg:sticky lg:top-0 z-50 w-full border-b border-border/70 bg-background/85 backdrop-blur-xl shadow-xs transition-all">
            <div class="container-app flex min-h-16 w-full flex-wrap items-center justify-between gap-3 px-4 py-2 sm:px-6">
                <div class="flex min-w-0 shrink-0 items-center">
                    <a class="group flex items-center gap-2.5 transition-transform duration-200 hover:scale-[1.02]" href=home_href>
                        <div class="flex h-9 w-9 items-center justify-center rounded-xl bg-gradient-to-tr from-primary to-orange-500 text-white shadow-md shadow-primary/25 transition-all duration-300 group-hover:shadow-primary/40 group-hover:rotate-3">
                            <svg class="h-5 w-5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
                                <polygon points="12 2 2 7 12 12 22 7 12 2" />
                                <polyline points="2 17 12 22 22 17" />
                                <polyline points="2 12 12 17 22 12" />
                            </svg>
                        </div>
                        <div class="flex items-center gap-1.5">
                            <span class="text-xl font-extrabold tracking-tight text-foreground">
                                "Rus"<span class="text-primary">"ToK"</span>
                            </span>
                            <span class="rounded-md bg-primary/10 border border-primary/20 px-1.5 py-0.5 text-[10px] font-bold text-primary tracking-wide">
                                "STORE"
                            </span>
                        </div>
                    </a>
                </div>

                <input id="storefront-mobile-navigation-toggle" type="checkbox" class="peer sr-only lg:hidden"
                    aria-controls="storefront-header-navigation" />
                <label for="storefront-mobile-navigation-toggle"
                    class="inline-flex min-h-11 cursor-pointer items-center gap-2 rounded-xl border border-border px-3 text-sm font-medium peer-focus-visible:ring-2 peer-focus-visible:ring-ring lg:hidden">
                    <span aria-hidden="true">"☰"</span>
                    {nav_menu}
                </label>
                <div id="storefront-header-navigation"
                    class="hidden w-full min-w-0 flex-wrap items-center gap-2 max-lg:max-h-[50svh] max-lg:overflow-y-auto max-lg:peer-checked:flex lg:flex lg:w-auto">
                    {navigation}
                </div>

                {search_available.then(|| view! { <HeaderSearchInput locale=locale.clone() /> })}

                <div class="flex min-w-0 flex-wrap items-center gap-3">
                    <div class="contents" data-storefront-header-actions="true">
                        {action_views}
                    </div>

                    {has_languages.then(|| view! {
                    <div class="relative">
                        <details class="group" data-storefront-language-switcher="true">
                            <summary class="inline-flex items-center gap-1.5 rounded-xl border border-border/80 bg-secondary/60 px-3 py-1.5 text-xs font-semibold text-foreground cursor-pointer hover:bg-secondary hover:border-primary/40 transition-all list-none shadow-xs">
                                <svg class="h-3.5 w-3.5 text-muted-foreground group-hover:text-primary transition-colors" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                                    <circle cx="12" cy="12" r="10" />
                                    <line x1="2" y1="12" x2="22" y2="12" />
                                    <path d="M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z" />
                                </svg>
                                <span>{nav_language}</span>
                                <svg class="h-3 w-3 text-muted-foreground transition-transform group-open:rotate-180" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                                    <polyline points="6 9 12 15 18 9" />
                                </svg>
                            </summary>
                            <ul class="absolute right-0 mt-2 w-36 rounded-xl border border-border/80 bg-popover/95 p-1.5 shadow-xl backdrop-blur-xl z-50">
                                {language_links}
                            </ul>
                        </details>
                    </div>
                    })}

                    {catalog_href.map(|href| view! {
                        <a href=href class="rounded-xl bg-primary px-4 py-2 text-xs font-semibold text-primary-foreground">
                            {cta_primary}
                        </a>
                    })}
                </div>
            </div>
        </header>
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use crate::shared::context::enabled_modules::EnabledModulesContext;

    #[test]
    fn ssr_header_renders_native_toggle_and_single_navigation_contribution() {
        let owner = Owner::new();
        let html = owner.with(|| {
            view! {
                <Header
                    locale="ru".to_string()
                    nav_home="Главная".to_string()
                    nav_catalog="Каталог".to_string()
                    nav_about="О нас".to_string()
                    nav_language="Язык".to_string()
                    cta_primary="Каталог".to_string()
                    catalog_href=None
                    search_available=false
                    navigation_views=vec![view! { <a href="/ru/custom">"Custom"</a> }.into_any()]
                />
            }
            .to_html()
        });
        assert!(html.contains("id=\"storefront-mobile-navigation-toggle\""));
        assert!(html.contains("for=\"storefront-mobile-navigation-toggle\""));
        assert!(html.contains("aria-controls=\"storefront-header-navigation\""));
        assert!(html.contains("type=\"checkbox\""));
        assert!(html.contains("Меню"));
        assert_eq!(html.matches("href=\"/ru/custom\"").count(), 1);
        assert!(!html.contains("О нас"));
    }

    #[test]
    fn ssr_search_form_uses_registered_route_and_only_enabled_scopes() {
        let owner = Owner::new();
        let html = owner.with(|| {
            provide_context(EnabledModulesContext::new(["forum".to_string()]));
            view! { <HeaderSearchInput locale="fr-CA".to_string() /> }.to_html()
        });
        assert!(html.contains("action=\"/fr-CA/modules/search\""));
        assert!(html.contains("name=\"source_modules\""));
        assert!(html.contains("value=\"forum\""));
        assert!(!html.contains("value=\"product\""));
        assert!(!html.contains("value=\"blog\""));
        assert!(html.contains("Rechercher"));
    }
}
