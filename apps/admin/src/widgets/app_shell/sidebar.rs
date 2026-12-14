use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::{use_location, use_query_map};
use leptos_ui_routing::{mounted_href, unmounted_path};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_current_user, use_tenant};

use crate::app::modules::{
    AdminSlot, ShellLinkSection, components_for_slot, module_navigation_entries,
};
use crate::app::providers::enabled_modules::use_enabled_modules;
use crate::use_admin_locale;
use crate::widgets::app_shell::core::{
    ModuleNavAudience, NavChild, build_module_nav_groups, href_is_active, module_group_icon,
    visible_shell_links,
};

#[component]
pub fn Sidebar(#[prop(into)] sidebar_open: Signal<bool>) -> impl IntoView {
    let i18n = use_admin_locale();
    #[cfg(feature = "ssr")]
    let document = crate::app::preferences::standalone_document();
    #[cfg(not(feature = "ssr"))]
    let document = false;
    let current_user = use_current_user();
    let tenant = use_tenant();
    let auth = use_auth();
    let shell_auth = auth.clone();
    let shell_authenticated = Signal::derive(move || {
        shell_auth.client_scope().is_ready()
            && current_user.with(|user| {
                user.as_ref()
                    .is_some_and(|user| !user.email_verification_required)
            })
    });
    let enabled_modules = use_enabled_modules();

    let nav_audience = Signal::derive(move || {
        current_user.with(|user| match user {
            Some(user) => ModuleNavAudience::new(&user.role, &user.permissions),
            None => ModuleNavAudience::new("", &[]),
        })
    });
    let module_nav_groups = Signal::derive(move || {
        let enabled = enabled_modules.get();
        nav_audience.with(|audience| {
            build_module_nav_groups(
                module_navigation_entries(),
                &enabled,
                audience,
                i18n.current().as_str(),
                i18n.translate("app.nav.overview").as_ref(),
                i18n.translate("app.nav.settings").as_ref(),
            )
        })
    });

    view! {
        <aside id="admin-navigation" class=move || {
            if document && !sidebar_open.get() {
                "flex max-h-[50svh] w-full min-h-0 flex-col border-b border-sidebar-border bg-sidebar text-sidebar-foreground md:hidden".to_owned()
            } else {
                format!(
                    "flex max-h-[50svh] w-full min-h-0 shrink-0 flex-col border-b border-sidebar-border bg-sidebar text-sidebar-foreground transition-[width] duration-200 ease-linear md:h-svh md:max-h-none md:border-b-0 md:border-r {}",
                    if sidebar_open.get() { "md:w-64" } else { "md:w-14" }
                )
            }
        }>
            <div class="hidden h-16 shrink-0 items-center px-2 md:flex">
                <A href=mounted_href("/dashboard") attr:class=move || {
                    format!(
                        "flex w-full items-center gap-2 rounded-lg px-2 py-2 text-left transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground {}",
                        if sidebar_open.get() { "" } else { "md:justify-center" }
                    )
                }>
                    <div class="flex h-8 w-8 items-center justify-center rounded-lg bg-sidebar-primary text-sidebar-primary-foreground">
                        <span class="text-sm font-semibold">"R"</span>
                    </div>
                    <div class=move || if sidebar_open.get() { "contents" } else { "contents md:hidden" }>
                        <div class="grid flex-1 text-left text-sm leading-tight">
                            <span class="truncate font-semibold">
                                {move || {
                                    tenant
                                        .get()
                                        .filter(|value| !value.trim().is_empty())
                                        .unwrap_or_else(|| i18n.translate("app.brand.title").to_string())
                                }}
                            </span>
                            <span class="truncate text-xs text-sidebar-foreground/60">
                                {move || current_user.get().map(|u| u.role).unwrap_or_else(|| i18n.translate("app.nav.workspace"))}
                            </span>
                        </div>
                    </div>
                </A>
            </div>

            <nav class="admin-sidebar-scrollbar flex min-h-0 flex-1 flex-col gap-1 overflow-x-hidden overflow-y-auto overscroll-contain px-2 py-2">
                <div class=move || if sidebar_open.get() { "contents" } else { "contents md:hidden" }>
                    <NavGroupLabel label=move || i18n.translate("app.nav.group.overview").to_string() />
                </div>
                <NavLink sidebar_open=sidebar_open href="/dashboard" icon="grid" label=move || i18n.translate("app.nav.dashboard").to_string() />

                {move || {
                    let enabled = enabled_modules.get();
                    let locale = i18n.current().as_str().to_owned();
                    let authenticated = shell_authenticated.get();
                    let (platform_admin, links) = nav_audience.with(|audience| {
                        let links = visible_shell_links(&enabled, audience, authenticated)
                            .filter(|link| link.section == ShellLinkSection::Management)
                            .collect::<Vec<_>>();
                        (authenticated && audience.is_admin(), links)
                    });
                    if !platform_admin && links.is_empty() {
                        return ().into_any();
                    }

                    view! {
                        <div class="pt-3">
                            <div class=move || if sidebar_open.get() { "contents" } else { "contents md:hidden" }>
                                <NavGroupLabel label=move || i18n.translate("app.nav.group.management").to_string() />
                            </div>
                            <Show when=move || platform_admin>
                                <NavContainer
                                    sidebar_open=sidebar_open
                                    label=move || i18n.translate("app.nav.group.platform").to_string()
                                    icon="box"
                                    children=vec![
                                        NavChild { href: "/modules".to_string(), label: i18n.translate("app.nav.modules").to_string() },
                                        NavChild { href: "/install".to_string(), label: i18n.translate("app.nav.installer").to_string() },
                                    ]
                                />
                            </Show>
                            {links.into_iter().map(|link| {
                                let label = (link.translate)(Some(&locale), link.label_key, link.label);
                                view! { <NavLink sidebar_open=sidebar_open href=link.href icon=link.icon label=label /> }
                            }).collect_view()}
                            {move || {
                                if !platform_admin {
                                    return ().into_any();
                                }
                                components_for_slot(AdminSlot::NavItem, Some(&enabled_modules.get()))
                                    .into_iter()
                                    .map(|component| (component.render)())
                                    .collect_view()
                                    .into_any()
                            }}
                        </div>
                    }
                    .into_any()
                }}

                {move || {
                    if !auth.client_scope().is_ready() {
                        return ().into_any();
                    }

                    let links = current_user.with(|user| {
                        user.as_ref().map(|user| {
                            // Deployment capabilities are composed by the host;
                            // each owner supplies its own link and admission rule.
                            [rustok_mcp_admin::mcp_admin_nav(&user.permissions)]
                                .into_iter()
                                .flatten()
                                .map(|(href, label)| NavChild {
                                    href: href.to_string(),
                                    label: label.to_string(),
                                })
                                .collect::<Vec<_>>()
                        }).unwrap_or_default()
                    });

                    if links.is_empty() {
                        return ().into_any();
                    }
                    view! {
                        <div class="pt-3">
                            <NavContainer
                                sidebar_open=sidebar_open
                                label=move || i18n.translate("app.nav.group.operations").to_string()
                                icon="activity"
                                children=links
                            />
                        </div>
                    }.into_any()
                }}

                <Show when=move || !module_nav_groups.get().is_empty()>
                    <div class="pt-3">
                        <div class=move || if sidebar_open.get() { "contents" } else { "contents md:hidden" }>
                            <NavGroupLabel label=move || i18n.translate("app.nav.modulePlugins").to_string() />
                        </div>
                        {move || {
                            module_nav_groups
                                .get()
                                .into_iter()
                                .map(|group| {
                                    let label = module_group_label(group.key);
                                    view! {
                                        <div class=move || if sidebar_open.get() { "contents" } else { "contents md:hidden" }>
                                            <NavGroupLabel label=label.clone() />
                                        </div>
                                        <div class="space-y-1">
                                            {group.items
                                                .into_iter()
                                                .map(|item| {
                                                    view! {
                                                        <NavContainer
                                                            sidebar_open=sidebar_open
                                                            label=item.label
                                                            icon=module_group_icon(group.key)
                                                            children=item.children
                                                        />
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    }
                                })
                                .collect_view()
                        }}
                    </div>
                </Show>

                {move || {
                    let enabled = enabled_modules.get();
                    let authenticated = shell_authenticated.get();
                    let locale = i18n.current().as_str().to_owned();
                    let links = nav_audience.with(|audience| {
                        visible_shell_links(&enabled, audience, authenticated)
                            .filter(|link| link.section == ShellLinkSection::Account)
                            .collect::<Vec<_>>()
                    });
                    if links.is_empty() {
                        return ().into_any();
                    }
                    view! {
                        <div class="pt-3">
                            <div class=move || if sidebar_open.get() { "contents" } else { "contents md:hidden" }>
                                <NavGroupLabel label=move || i18n.translate("app.nav.group.account").to_string() />
                            </div>
                            {links.into_iter().map(|link| {
                                let label = (link.translate)(Some(&locale), link.label_key, link.label);
                                view! { <NavLink sidebar_open=sidebar_open href=link.href icon=link.icon label=label /> }
                            }).collect_view()}
                        </div>
                    }.into_any()
                }}
            </nav>

            <div class="hidden shrink-0 border-t border-sidebar-border p-2 md:block">
                <div class=move || {
                    format!(
                        "flex items-center gap-3 rounded-lg px-2 py-2 text-sm transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground {}",
                        if sidebar_open.get() { "" } else { "md:justify-center" }
                    )
                }>
                    <div class="flex h-8 w-8 items-center justify-center rounded-lg bg-sidebar-accent text-sm font-semibold text-sidebar-accent-foreground">
                        {move || current_user.get().and_then(|u| u.name.as_ref().and_then(|n| n.chars().next())).unwrap_or('?')}
                    </div>
                    <div class=move || if sidebar_open.get() { "contents" } else { "contents md:hidden" }>
                        <div class="grid min-w-0 flex-1 text-left text-sm leading-tight">
                            <span class="truncate font-semibold">
                                {move || current_user.get().and_then(|u| u.name.clone()).unwrap_or_else(|| i18n.translate("app.menu.defaultUser").to_string())}
                            </span>
                            <span class="truncate text-xs text-sidebar-foreground/60">
                                {move || current_user.get().map(|u| u.email.clone()).unwrap_or_default()}
                            </span>
                        </div>
                    </div>
                </div>
            </div>
        </aside>
    }
}

#[component]
fn NavGroupLabel(#[prop(into)] label: TextProp) -> impl IntoView {
    view! {
        <p class="mt-2 px-2 py-1 text-xs font-medium text-sidebar-foreground/70 first:mt-0">
            {move || label.get()}
        </p>
    }
}

#[component]
fn NavContainer(
    #[prop(into)] sidebar_open: Signal<bool>,
    #[prop(into)] label: TextProp,
    icon: &'static str,
    children: Vec<NavChild>,
) -> impl IntoView {
    let location = use_location();
    let query = use_query_map();
    let expanded = RwSignal::new(false);
    let children = StoredValue::new(children);
    let label_for_title = label.clone();
    let label_for_button = label.clone();

    let is_active = Memo::new(move |_| {
        let path = location.pathname.get();
        let module_query = query.get().get("module_slug");
        children.get_value().iter().any(|child| {
            href_is_active(unmounted_path(&path), module_query.as_deref(), &child.href)
        })
    });
    let is_open = Memo::new(move |_| expanded.get() || is_active.get());
    let container_class = move || {
        format!(
            "flex h-8 w-full items-center gap-2 rounded-md px-2 text-sm transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground {} {}",
            if sidebar_open.get() {
                ""
            } else {
                "md:justify-center"
            },
            if is_active.get() {
                "bg-sidebar-accent text-sidebar-accent-foreground font-medium"
            } else {
                "text-sidebar-foreground/80"
            }
        )
    };
    let render_children = move || {
        view! {
            <div class="ml-4 space-y-1 border-l border-sidebar-border/70 pl-2">
                {children
                    .get_value()
                    .into_iter()
                    .map(|child| view! {
                        <NavLink
                            sidebar_open=Signal::derive(move || true)
                            href=child.href
                            icon="dot"
                            label=child.label
                        />
                    })
                    .collect_view()}
            </div>
        }
    };

    #[cfg(feature = "ssr")]
    if use_context::<rustok_ui_transport::UiTransportPath>()
        == Some(rustok_ui_transport::UiTransportPath::Graphql)
    {
        return view! {
            <details class="group space-y-1" open=move || is_active.get()>
                <summary title=move || label_for_title.get() class=container_class>
                    <NavIcon d=icon />
                    <span class="truncate">{move || label_for_button.get()}</span>
                    <span class="ml-auto inline-flex h-4 w-4 items-center justify-center group-open:rotate-90">
                        <NavIcon d="chevron" />
                    </span>
                </summary>
                {render_children}
            </details>
        }.into_any();
    }

    view! {
        <div class="space-y-1">
            <button
                type="button"
                title=move || label_for_title.get()
                class=container_class
                on:click=move |_| set_expanded(expanded, !expanded.get())
            >
                <NavIcon d=icon />
                <span class=move || if sidebar_open.get() { "truncate" } else { "truncate md:hidden" }>
                    {move || label_for_button.get()}
                </span>
                <span class=move || {
                    format!(
                        "ml-auto inline-flex h-4 w-4 shrink-0 items-center justify-center transition-transform {} {}",
                        if sidebar_open.get() { "" } else { "md:hidden" },
                        if is_open.get() { "rotate-90" } else { "" }
                    )
                }>
                    <NavIcon d="chevron" />
                </span>
            </button>
            <Show when=move || is_open.get()>
                <div class=move || if sidebar_open.get() { "contents" } else { "contents md:hidden" }>
                    {render_children}
                </div>
            </Show>
        </div>
    }.into_any()
}

#[component]
fn NavLink(
    #[prop(into)] sidebar_open: Signal<bool>,
    #[prop(into)] href: String,
    icon: &'static str,
    #[prop(into)] label: TextProp,
) -> impl IntoView {
    let location = use_location();
    let query = use_query_map();
    let label_text = label.clone();
    let label_for_title = label.clone();
    let href_for_active = href.clone();
    let is_active = move || {
        let path = location.pathname.get();
        let module_query = query.get().get("module_slug");
        href_is_active(
            unmounted_path(&path),
            module_query.as_deref(),
            &href_for_active,
        )
    };

    view! {
        <A
            href=mounted_href(&href)
            attr:title=move || label_for_title.get()
            attr:class=move || format!(
                "flex h-8 items-center gap-2 rounded-md px-2 text-sm transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground {} {}",
                if sidebar_open.get() { "" } else { "md:justify-center" },
                if is_active() { "bg-sidebar-accent text-sidebar-accent-foreground font-medium" } else { "text-sidebar-foreground/80" }
            )
        >
            <NavIcon d=icon />
            <span class=move || if sidebar_open.get() { "truncate" } else { "truncate md:hidden" }>
                {move || label_text.get()}
            </span>
        </A>
    }
}

#[component]
fn NavIcon(d: &'static str) -> impl IntoView {
    let path = match d {
        "activity" => "M13 10V3L4 14h7v7l9-11h-7z",
        "box" => "M20 7l-8-4-8 4m16 0l-8 4m8-4v10l-8 4m0-10L4 7m8 4v10M4 7v10l8 4",
        "chevron" => "M9 5l7 7-7 7",
        "content" => "M4 6h16M4 12h16M4 18h10",
        "commerce" => {
            "M6 6h15l-1.5 9h-12L6 6zM6 6 5 3H3m6 18a1 1 0 1 0 0-2 1 1 0 0 0 0 2zm9 0a1 1 0 1 0 0-2 1 1 0 0 0 0 2z"
        }
        "dot" => "M12 12h.01",
        "grid" => "M3 3h7v7H3V3zm11 0h7v7h-7V3zM3 14h7v7H3v-7zm11 0h7v7h-7v-7z",
        "list" => "M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01",
        "lock" => "M7 11V7a5 5 0 0 1 10 0v4M5 11h14v10H5V11z",
        "runtime" => "M4 17l6-6-4-4m8 0h6m-6 5h6m-6 5h6",
        "settings" => {
            "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zm8.94 3a8.1 8.1 0 0 0-.56-1.35l1.07-1.07-2.03-2.03-1.07 1.07A8.1 8.1 0 0 0 17 7.06V5.5h-2.87l-.38-1.5h-3.5l-.38 1.5H7v1.56c-.47.15-.92.34-1.35.56L4.58 6.55 2.55 8.58l1.07 1.07c-.22.43-.41.88-.56 1.35H1.5v2.87l1.56.38c.15.47.34.92.56 1.35l-1.07 1.07 2.03 2.03 1.07-1.07c.43.22.88.41 1.35.56v1.56h2.87l.38 1.5h3.5l.38-1.5H17v-1.56c.47-.15.92-.34 1.35-.56l1.07 1.07 2.03-2.03-1.07-1.07c.22-.43.41-.88.56-1.35l1.56-.38V11h-1.56z"
        }
        "user" => "M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2M12 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z",
        "users" => {
            "M17 20h5v-2a3 3 0 0 0-5.36-1.86M17 20H7m10 0v-2c0-.66-.13-1.28-.36-1.86M7 20H2v-2a3 3 0 0 1 5.36-1.86M15 7a3 3 0 1 1-6 0 3 3 0 0 1 6 0z"
        }
        value => value,
    };

    view! {
        <svg class="h-4 w-4 shrink-0 transition-colors" fill="none" viewBox="0 0 24 24" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <path d=path />
        </svg>
    }
}

fn set_expanded(expanded: RwSignal<bool>, next: bool) {
    expanded.set(next);
}

fn module_group_label(group: &str) -> String {
    let i18n = use_admin_locale();

    match group {
        "Content" => i18n.translate("app.nav.group.content").to_string(),
        "Commerce" => i18n.translate("app.nav.group.commerce").to_string(),
        "Runtime" => i18n.translate("app.nav.group.runtime").to_string(),
        "Governance" => i18n.translate("app.nav.group.governance").to_string(),
        "Automation" => i18n.translate("app.nav.group.automation").to_string(),
        _ => i18n.translate("app.nav.group.other").to_string(),
    }
}
