use crate::modules::{
    StorefrontPageLookup, StorefrontSlot, components_for_slot, init_modules, page_for_route_segment,
};
use crate::pages::home::HomePage;
use crate::shared::context::enabled_modules::{EnabledModulesProvider, use_enabled_modules};
use crate::shared::context::module_request::ModuleRequestProvider;
use crate::shared::local::locale_strings;
use crate::widgets::footer::Footer;
use crate::widgets::header::Header;
use crate::widgets::section_navigation::{SectionNavigation, SectionShortcuts};
use leptos::prelude::*;
use rustok_ui_core::UiRouteContext;
use std::collections::{HashMap, HashSet};

fn catalog_href(enabled_modules: &HashSet<String>) -> Option<String> {
    match page_for_route_segment("products", Some(enabled_modules)) {
        StorefrontPageLookup::Found(page) if page.module_slug == "product" => {
            use_context::<UiRouteContext>()
                .map(|context| context.module_route_base(page.route_segment))
        }
        _ => None,
    }
}

#[component]
fn StorefrontLayout(locale: String, body: AnyView) -> impl IntoView {
    let strings = locale_strings(locale.as_str());
    #[cfg(feature = "ssr")]
    let request_tenant = use_context::<rustok_api::TenantContext>()
        .map(|tenant| tenant.slug)
        .unwrap_or_default();
    #[cfg(not(feature = "ssr"))]
    let request_tenant = crate::shared::api::configured_tenant_slug().unwrap_or_default();
    let enabled_modules = use_enabled_modules().get_untracked();
    let catalog_href = catalog_href(&enabled_modules);
    let section_shortcuts = use_context::<SectionShortcuts>().unwrap_or_default();
    #[cfg(feature = "ssr")]
    if !section_shortcuts.0.is_empty() {
        let (header_locale, footer_locale) = (locale.clone(), locale.clone());
        let (header_links, footer_links) = (section_shortcuts.clone(), section_shortcuts.clone());
        provide_context(rustok_navigation_storefront::NavigationMenuFallbacks {
            header: Some(std::sync::Arc::new(move || {
                view! { <SectionNavigation locale=header_locale.clone() links=header_links.clone() /> }.into_any()
            })),
            footer: Some(std::sync::Arc::new(move || {
                view! { <SectionNavigation locale=footer_locale.clone() links=footer_links.clone() footer=true /> }.into_any()
            })),
        });
    }
    let search_available = matches!(
        page_for_route_segment("search", Some(&enabled_modules)),
        StorefrontPageLookup::Found(_)
    );
    let header_navigation_views =
        components_for_slot(StorefrontSlot::HeaderNavigation, Some(&enabled_modules))
            .into_iter()
            .map(|module| (module.render)())
            .collect::<Vec<_>>();
    let header_action_views =
        components_for_slot(StorefrontSlot::HeaderActions, Some(&enabled_modules))
            .into_iter()
            .map(|module| (module.render)())
            .collect::<Vec<_>>();
    let footer_navigation_views =
        components_for_slot(StorefrontSlot::FooterNavigation, Some(&enabled_modules))
            .into_iter()
            .map(|module| (module.render)())
            .collect::<Vec<_>>();

    let default_footer = (footer_navigation_views.is_empty() && !section_shortcuts.0.is_empty())
        .then(|| view! { <SectionNavigation locale=locale.clone() links=section_shortcuts.clone() footer=true /> }.into_any());

    #[cfg(feature = "ssr")]
    let cart_hide_locale_prefix = crate::locale_urls::bare_navigation().then_some("true");
    #[cfg(not(feature = "ssr"))]
    let cart_hide_locale_prefix: Option<&'static str> = None;
    let cart_host_tenant = request_tenant.clone();
    view! {
        <div class="min-h-screen bg-background text-foreground" data-rustok-storefront-tenant=request_tenant>
            <Header
                locale=locale.clone()
                nav_home=strings.nav_home
                nav_catalog=strings.nav_catalog
                nav_about=strings.nav_about
                nav_language=strings.nav_language
                cta_primary=strings.cta_primary
                catalog_href=catalog_href
                search_available=search_available
                navigation_views=header_navigation_views
                action_views=header_action_views
            />

            {body}

            // Host-only composition point: Cart owns the client UI and receives this public
            // request tenant and locale, never a cookie, token or user profile.
            <span data-rustok-cart-host="true" data-tenant=cart_host_tenant data-locale=locale.clone() data-hide-locale-prefix=cart_hide_locale_prefix></span>

            <Footer
                tagline=strings.footer_tagline
                navigation_views=footer_navigation_views
                default_navigation=default_footer
            />
        </div>
    }
}

#[component]
fn StorefrontShellContent(locale: String, published_home: Option<ChildrenFn>) -> impl IntoView {
    if let Some(render_home) = published_home {
        let body = view! { <main class="w-full">{render_home()}</main> }.into_any();
        return view! { <StorefrontLayout locale=locale body=body /> }.into_any();
    }
    let strings = locale_strings(locale.as_str());
    let enabled_modules = use_enabled_modules().get_untracked();
    let catalog_href = catalog_href(&enabled_modules);
    let after_hero_views =
        components_for_slot(StorefrontSlot::HomeAfterHero, Some(&enabled_modules))
            .into_iter()
            .map(|module| (module.render)())
            .collect::<Vec<_>>();
    let after_catalog_views =
        components_for_slot(StorefrontSlot::HomeAfterCatalog, Some(&enabled_modules))
            .into_iter()
            .map(|module| (module.render)())
            .collect::<Vec<_>>();
    let before_footer_views =
        components_for_slot(StorefrontSlot::HomeBeforeFooter, Some(&enabled_modules))
            .into_iter()
            .map(|module| (module.render)())
            .collect::<Vec<_>>();

    let body = view! {
        <HomePage
            hero_title=strings.hero_title
            hero_subtitle=strings.hero_subtitle
            cta_primary=strings.cta_primary
            cta_secondary=strings.cta_secondary
            catalog_href=catalog_href
            story_title=strings.story_title
            story_body=strings.story_body
            after_hero_views=after_hero_views
            after_catalog_views=after_catalog_views
            before_footer_views=before_footer_views
        />
    }
    .into_any();

    view! { <StorefrontLayout locale=locale body=body /> }.into_any()
}

#[component]
pub fn StorefrontRouteNotFound(locale: String) -> impl IntoView {
    let (title, description) = crate::shared::local::route_not_found_strings(&locale);
    view! {
        <main class="container-app px-4 py-16">
            <section role="alert" class="mx-auto max-w-3xl rounded-2xl border border-border bg-card p-8 shadow-sm">
                <h1 class="text-3xl font-bold text-card-foreground">{title}</h1>
                <p class="mt-3 text-sm text-muted-foreground">{description}</p>
            </section>
        </main>
    }
}

/// Optional published section owner with a host-provided default body and Shop slots.
#[cfg(feature = "ssr")]
#[derive(Clone)]
pub(crate) struct StorefrontSectionDecoration(
    pub  std::sync::Arc<
        dyn Fn(
                Option<ChildrenFn>,
                Option<rustok_pages_storefront::ShopCatalogSlotRenderer>,
                Option<rustok_pages_storefront::BlogEditorialSlotRenderer>,
                Option<rustok_pages_storefront::ForumWorkspaceRenderer>,
            ) -> AnyView
            + Send
            + Sync,
    >,
);

#[component]
fn StorefrontModulePageContent(locale: String, route_segment: String) -> impl IntoView {
    let enabled_modules = use_enabled_modules().get_untracked();
    #[cfg(feature = "ssr")]
    let section_owner = use_context::<StorefrontSectionDecoration>();
    #[cfg(all(feature = "ssr", feature = "ui-commerce"))]
    if route_segment == "shop" {
        let body = match catalog_href(&enabled_modules) {
            Some(catalog_href) => {
                let product_locale = locale.clone();
                let product_catalog_href = catalog_href.clone();
                let fallback: ChildrenFn = std::sync::Arc::new(move || {
                    view! {
                        <rustok_product_storefront::ShopCatalogPreview
                            locale=product_locale.clone() catalog_href=product_catalog_href.clone()
                        />
                    }
                    .into_any()
                });
                let decoration = Some(match section_owner {
                    Some(render) => {
                        use rustok_pages_storefront::ShopCatalogSlot;
                        let slot_locale = locale.clone();
                        let slot_catalog = catalog_href.clone();
                        let shop_slot: rustok_pages_storefront::ShopCatalogSlotRenderer =
                            std::sync::Arc::new(move |requests| {
                                requests.into_iter().filter_map(|request| {
                                    let body = if request.kind == ShopCatalogSlot::Categories {
                                        view! {
                                            <rustok_product_storefront::ShopCatalogCategories locale=slot_locale.clone()
                                                catalog_href=slot_catalog.clone() />
                                        }.into_any()
                                    } else {
                                        let limit = request.kind.product_count()?;
                                        view! {
                                            <rustok_product_storefront::ShopNewProducts locale=slot_locale.clone()
                                                catalog_href=slot_catalog.clone() limit category_id=request.category_id.clone() />
                                        }.into_any()
                                    };
                                    Some((request, body))
                                }).collect()
                            });
                        (render.0)(Some(fallback), Some(shop_slot), None, None)
                    }
                    None => fallback(),
                });
                let catalog_tools = Some(
                    view! {
                        <rustok_product_storefront::ShopCatalogSearch
                            locale=locale.clone() catalog_href=catalog_href.clone()
                        />
                    }
                    .into_any(),
                );
                view! {
                    <main>
                        <rustok_commerce_storefront::ShopHome locale=locale.clone()
                            catalog_href catalog_tools decoration />
                    </main>
                }
                .into_any()
            }
            None => view! { <StorefrontRouteNotFound locale=locale.clone() /> }.into_any(),
        };
        return view! { <StorefrontLayout locale body /> }.into_any();
    }
    #[cfg(all(feature = "ssr", feature = "ui-blog"))]
    if route_segment == "blog"
        && let Some(render) = section_owner.as_ref()
        && let StorefrontPageLookup::Found(page) =
            page_for_route_segment("blog", Some(&enabled_modules))
    {
        let render_archive = page.render;
        let fallback: ChildrenFn = std::sync::Arc::new(move || render_archive().into_any());
        let routes = use_context::<crate::SectionDocumentLinks>();
        let index_href = routes.map(|links| links.canonical).unwrap_or_else(|| {
            use_context::<rustok_ui_core::UiRouteContext>()
                .unwrap_or_default()
                .module_route_base("blog")
        });
        let slot_locale = locale.clone();
        let slot: rustok_pages_storefront::BlogEditorialSlotRenderer =
            std::sync::Arc::new(move |plan| {
                use rustok_pages_storefront::BlogEditorialSlot;
                let marker =
                    |kind: BlogEditorialSlot| plan.slots.contains(&kind).then_some(kind.marker());
                view! {
                    <rustok_blog_storefront::BlogEditorialContent
                        locale=slot_locale.clone() index_href=index_href.clone()
                        featured=marker(BlogEditorialSlot::Featured)
                        categories=marker(BlogEditorialSlot::Categories)
                        latest=marker(BlogEditorialSlot::Latest)
                        search=marker(BlogEditorialSlot::Search)
                        search_category_id=plan.search_category_id
                        rss=marker(BlogEditorialSlot::Rss)
                        tags=marker(BlogEditorialSlot::Tags)
                        archive=marker(BlogEditorialSlot::Archive)
                        archive_label=plan.archive_label
                        tag_limit=plan.tag_limit.count()
                        latest_limit=plan.latest_limit.count()
                        latest_list=plan.latest_layout.is_list()
                        latest_category_id=plan.latest_category_id
                        latest_tag=plan.latest_tag
                        root_categories_only=plan.category_depth.root_only()
                        category_limit=plan.category_limit.count()
                        published_categories_only=plan.category_content.published_only()
                        featured_pinned_only=plan.featured_source.pinned_only()
                        featured_slug=plan.featured_slug
                        featured_wide=plan.featured_layout.is_wide()
                        featured_hide_excerpt=plan.featured_hide_excerpt
                        latest_hide_excerpt=plan.latest_hide_excerpt
                        featured_byline=rustok_blog_storefront::EditorialByline {
                            show_author: plan.featured_byline.show_author(),
                            show_date: plan.featured_byline.show_date(),
                        }
                        latest_byline=rustok_blog_storefront::EditorialByline {
                            show_author: plan.latest_byline.show_author(),
                            show_date: plan.latest_byline.show_date(),
                        }
                    />
                }
                .into_any()
            });
        let content = (render.0)(Some(fallback), None, Some(slot), None);
        let body = view! { <main class="container-app px-4 py-10">{content}</main> }.into_any();
        return view! { <StorefrontLayout locale body /> }.into_any();
    }
    let body = match page_for_route_segment(route_segment.as_str(), Some(&enabled_modules)) {
        StorefrontPageLookup::Found(page) => {
            #[cfg(feature = "ssr")]
            let (decoration, module_body) = match section_owner {
                #[cfg(feature = "ui-forum")]
                Some(render) if route_segment == "forum" => {
                    let page_render = page.render;
                    let fallback: ChildrenFn = std::sync::Arc::new(move || page_render());
                    let forum_slot: rustok_pages_storefront::ForumWorkspaceRenderer =
                        std::sync::Arc::new(move |plan| {
                            provide_context(rustok_forum_storefront::ForumBlockLayout {
                                categories: plan.categories,
                                topics: plan.topics,
                                opening: plan.opening,
                                replies: plan.replies,
                                outline: plan.outline,
                                tags: plan.tags,
                                composer: plan.composer,
                                breadcrumbs: plan.breadcrumbs,
                                actions: plan.actions,
                                new_topic: plan.new_topic,
                                listing_header: plan.listing_header,
                                feed_filters: plan.feed_filters,
                                related_topics: plan.related_topics,
                            });
                            page_render()
                        });
                    (
                        None,
                        (render.0)(Some(fallback), None, None, Some(forum_slot)),
                    )
                }
                Some(render) => (Some((render.0)(None, None, None, None)), (page.render)()),
                None => (None, (page.render)()),
            };
            #[cfg(not(feature = "ssr"))]
            let (decoration, module_body): (Option<AnyView>, AnyView) = (None, (page.render)());
            if page.full_width {
                view! {
                    <main class="w-full px-2 sm:px-6 py-4">
                        {decoration}
                        {module_body}
                    </main>
                }
                .into_any()
            } else {
                view! {
                    <main class="container-app px-4 py-16">
                        <section class="mx-auto max-w-5xl space-y-6">
                            <div class="space-y-2">
                                <p class="text-xs font-semibold uppercase tracking-[0.24em] text-muted-foreground">
                                    {page.module_slug}
                                </p>
                                <h1 class="text-4xl font-bold text-foreground">{page.title}</h1>
                            </div>
                            {decoration}
                            {module_body}
                        </section>
                    </main>
                }
                .into_any()
            }
        }
        StorefrontPageLookup::Disabled | StorefrontPageLookup::Missing => {
            view! { <StorefrontRouteNotFound locale=locale.clone() /> }.into_any()
        }
    };

    view! { <StorefrontLayout locale=locale body=body /> }.into_any()
}

#[component]
pub fn StorefrontShell(
    locale: String,
    enabled_modules: Vec<String>,
    query_params: HashMap<String, String>,
    #[prop(optional)] fetch_initial: bool,
    #[prop(optional_no_strip)] published_home: Option<ChildrenFn>,
) -> impl IntoView {
    init_modules();
    let locale = StoredValue::new(locale);
    let published_home = StoredValue::new(published_home);

    view! {
        <EnabledModulesProvider initial_modules=enabled_modules locale=locale.get_value() fetch_initial=fetch_initial>
            <ModuleRequestProvider
                locale=Some(locale.get_value())
                route_segment=None
                subpath=None
                query_params=query_params.clone()
            >
                <StorefrontShellContent locale=locale.get_value() published_home=published_home.get_value() />
            </ModuleRequestProvider>
        </EnabledModulesProvider>
    }
}

#[component]
pub fn StorefrontModulePage(
    locale: String,
    enabled_modules: Vec<String>,
    route_segment: String,
    query_params: HashMap<String, String>,
    #[prop(optional)] fetch_initial: bool,
) -> impl IntoView {
    init_modules();
    let locale = StoredValue::new(locale);
    let route_segment = StoredValue::new(route_segment);

    view! {
        <EnabledModulesProvider initial_modules=enabled_modules locale=locale.get_value() fetch_initial=fetch_initial>
            <ModuleRequestProvider
                locale=Some(locale.get_value())
                route_segment=Some(route_segment.get_value())
                subpath=None
                query_params=query_params.clone()
            >
                <StorefrontModulePageContent locale=locale.get_value() route_segment=route_segment.get_value() />
            </ModuleRequestProvider>
        </EnabledModulesProvider>
    }
}
