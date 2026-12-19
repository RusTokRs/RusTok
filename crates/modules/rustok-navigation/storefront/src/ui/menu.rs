use leptos::prelude::*;
use rustok_ui_core::UiRouteContext;

use crate::model::{
    StorefrontMenu, StorefrontMenuItem, StorefrontMenuLocation, StorefrontNavigationSnapshot,
};
use crate::transport;

#[derive(Clone, Copy)]
enum MenuPresentation {
    Header,
    Footer,
}

/// Optional generated navigation for document hosts when no authored menu is
/// published at a location. A published menu, including an empty menu, wins.
#[derive(Clone, Default)]
pub struct NavigationMenuFallbacks {
    pub header: Option<ChildrenFn>,
    pub footer: Option<ChildrenFn>,
}

#[component]
pub fn NavigationSnapshotProvider(
    snapshot: StorefrontNavigationSnapshot,
    children: Children,
) -> impl IntoView {
    provide_context(snapshot);
    children()
}

#[component]
pub fn NavigationHeaderMenu() -> impl IntoView {
    view! {
        <ActiveMenu
            location=StorefrontMenuLocation::Header
            presentation=MenuPresentation::Header
        />
    }
}

#[component]
pub fn NavigationView() -> impl IntoView {
    view! {
        <ActiveMenu
            location=StorefrontMenuLocation::Footer
            presentation=MenuPresentation::Footer
        />
    }
}

#[component]
fn ActiveMenu(location: StorefrontMenuLocation, presentation: MenuPresentation) -> AnyView {
    let fallback =
        use_context::<NavigationMenuFallbacks>().and_then(|fallbacks| match presentation {
            MenuPresentation::Header => fallbacks.header,
            MenuPresentation::Footer => fallbacks.footer,
        });
    if let Some(snapshot) = use_context::<StorefrontNavigationSnapshot>() {
        return snapshot
            .menu(location)
            .cloned()
            .map(|menu| render_menu(menu, presentation))
            .unwrap_or_else(|| {
                fallback
                    .as_ref()
                    .map_or_else(hidden_menu, |render| render())
            });
    }

    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let menu_resource = Resource::new_blocking(
        move || locale.clone(),
        move |locale| async move { transport::fetch_active_menu(location, locale).await },
    );

    view! {
        <Suspense fallback=|| ()>
            {move || {
                let fallback = fallback.clone();
                Suspend::new(async move {
                    match menu_resource.await {
                        Ok(Some(menu)) => render_menu(menu, presentation),
                        Ok(None) => fallback.as_ref().map_or_else(hidden_menu, |render| render()),
                        Err(_) => hidden_menu(),
                    }
                })
            }}
        </Suspense>
    }
    .into_any()
}

fn hidden_menu() -> AnyView {
    view! { <span class="hidden"></span> }.into_any()
}

fn render_menu(menu: StorefrontMenu, presentation: MenuPresentation) -> AnyView {
    match presentation {
        MenuPresentation::Header => render_header_menu(menu),
        MenuPresentation::Footer => render_footer_menu(menu),
    }
}

fn render_header_menu(menu: StorefrontMenu) -> AnyView {
    let label = menu.name;
    view! {
        <nav class="flex min-w-0 items-center" aria-label=label>
            <ul class="flex min-w-0 flex-wrap items-start gap-x-6 gap-y-3">
                {menu.items.into_iter().map(render_header_item).collect_view()}
            </ul>
        </nav>
    }
    .into_any()
}

fn render_header_item(item: StorefrontMenuItem) -> AnyView {
    if item.children.is_empty() {
        return view! {
            <li>
                <a class="text-sm text-muted-foreground hover:text-foreground transition-colors" href=item.url>
                    {item.title}
                </a>
            </li>
        }
        .into_any();
    }

    view! {
        <li class="relative">
            <details class="group">
                <summary class="cursor-pointer list-none text-sm text-muted-foreground hover:text-foreground transition-colors">
                    {item.title}
                </summary>
                <ul class="mt-2 space-y-1 rounded-md border border-border bg-popover p-2 lg:absolute lg:left-0 lg:z-50 lg:min-w-48 lg:shadow-md">
                    {item.children.into_iter().map(render_header_child).collect_view()}
                </ul>
            </details>
        </li>
    }
    .into_any()
}

fn render_header_child(item: StorefrontMenuItem) -> AnyView {
    let nested = (!item.children.is_empty()).then(|| {
        view! {
            <ul class="mt-1 border-l border-border pl-3">
                {item.children.into_iter().map(render_header_child).collect_view()}
            </ul>
        }
    });
    view! {
        <li>
            <a class="block rounded px-3 py-2 text-sm text-popover-foreground hover:bg-accent hover:text-accent-foreground" href=item.url>
                {item.title}
            </a>
            {nested}
        </li>
    }
    .into_any()
}

fn render_footer_menu(menu: StorefrontMenu) -> AnyView {
    let label = menu.name;
    view! {
        <nav aria-label=label>
            <ul class="flex flex-wrap justify-center gap-x-6 gap-y-3">
                {menu.items.into_iter().map(render_footer_item).collect_view()}
            </ul>
        </nav>
    }
    .into_any()
}

fn render_footer_item(item: StorefrontMenuItem) -> AnyView {
    let nested = (!item.children.is_empty()).then(|| {
        view! {
            <ul class="mt-2 space-y-1">
                {item.children.into_iter().map(render_footer_item).collect_view()}
            </ul>
        }
    });
    view! {
        <li>
            <a class="text-sm text-muted-foreground hover:text-foreground transition-colors" href=item.url>
                {item.title}
            </a>
            {nested}
        </li>
    }
    .into_any()
}
