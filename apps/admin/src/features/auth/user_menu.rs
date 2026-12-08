use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_ui_routing::mounted_href;

use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_current_user};
use rustok_ui_leptos::{Icon, IconName};

use crate::use_admin_locale;

#[component]
pub fn UserMenu() -> impl IntoView {
    let i18n = use_admin_locale();
    let auth = use_auth();
    let current_user = use_current_user();

    let (open, set_open) = signal(false);
    let (logout_failed, set_logout_failed) = signal(false);
    let (logout_busy, set_logout_busy) = signal(false);
    let logout_loading = auth.is_loading();
    let logout_scope = Signal::derive({
        let auth = auth.clone();
        move || auth.client_scope()
    });

    let handle_logout = Callback::new(move |scope| {
        if auth.is_loading().try_get_untracked().unwrap_or(true)
            || set_logout_busy.try_update(|busy| {
                if *busy {
                    false
                } else {
                    *busy = true;
                    true
                }
            }) != Some(true)
        {
            return;
        }
        set_logout_failed.set(false);
        let auth = auth.clone();
        spawn_local(async move {
            if auth.sign_out(scope).await.is_err() {
                let _ = set_logout_failed.try_update(|failed| *failed = true);
            }
            let _ = set_logout_busy.try_update(|busy| *busy = false);
        });
    });

    let toggle_menu = move |_| {
        set_open.update(|v| *v = !*v);
    };

    view! {
        <div class="relative">
            <button
                on:click=toggle_menu
                class="flex items-center gap-2 rounded-lg p-2 transition-colors hover:bg-accent"
            >
                <div class="flex h-8 w-8 items-center justify-center rounded-full bg-primary">
                    <span class="text-sm font-semibold text-primary-foreground">
                        {move || {
                            current_user
                                .get()
                                .and_then(|u| u.name.clone())
                                .and_then(|n| n.chars().next())
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| i18n.translate("app.menu.userInitial").to_string())
                        }}
                    </span>
                </div>
                <div class="hidden text-left md:block">
                    <p class="text-sm font-medium text-foreground">
                        {move || {
                            current_user
                                .get()
                                .and_then(|u| u.name.clone())
                                .unwrap_or_else(|| i18n.translate("app.menu.defaultUser").to_string())
                        }}
                    </p>
                    <p class="text-xs text-muted-foreground">
                        {move || {
                            current_user
                                .get()
                                .map(|u| u.role.clone())
                                .unwrap_or_else(|| "user".to_string())
                        }}
                    </p>
                </div>
                {move || {
                    let name = if open.get() { IconName::ChevronUp } else { IconName::ChevronDown };
                    view! { <Icon name=name class="h-4 w-4 text-muted-foreground" /> }
                }}
            </button>

            <Show when=move || open.get()>
                <div class="absolute right-0 z-50 mt-2 w-56 rounded-lg border border-border bg-popover py-1 shadow-md">
                    <div class="border-b border-border px-4 py-3">
                        <p class="text-sm font-medium text-popover-foreground">
                            {move || {
                                current_user
                                    .get()
                                    .and_then(|u| u.name.clone())
                                    .unwrap_or_else(|| i18n.translate("app.menu.defaultUser").to_string())
                            }}
                        </p>
                        <p class="truncate text-xs text-muted-foreground">
                            {move || {
                                current_user
                                    .get()
                                    .map(|u| u.email.clone())
                                    .unwrap_or_default()
                            }}
                        </p>
                    </div>

                    <div class="py-1">
                        <DropdownLink href="/profile" icon="user">
                            {move || i18n.translate("app.menu.profile")}
                        </DropdownLink>
                        <DropdownLink href="/security" icon="lock">
                            {move || i18n.translate("app.menu.security")}
                        </DropdownLink>
                    </div>

                    <div class="border-t border-border py-1">
                        {move || {
                            let scope = logout_scope.get();
                            view! {
                                <button
                                    on:click=move |_| handle_logout.run(scope)
                                    disabled=move || !scope.is_ready() || logout_busy.get() || logout_loading.get()
                                    class="flex w-full items-center gap-3 px-4 py-2 text-sm text-destructive transition-colors hover:bg-destructive/10 disabled:opacity-50"
                                >
                                    <MenuIcon icon="logout" />
                                    <span>{move || i18n.translate("app.menu.signOut")}</span>
                                </button>
                            }
                        }}
                        <Show when=move || logout_failed.get()>
                            <p role="alert" class="px-4 py-2 text-sm text-destructive">
                                {move || i18n.translate("app.menu.signOutFailed")}
                            </p>
                        </Show>
                    </div>
                </div>
            </Show>
        </div>
    }
}

#[component]
fn dropdown_link(href: &'static str, icon: &'static str, children: Children) -> impl IntoView {
    view! {
        <A
            href=mounted_href(href)
            attr:class="flex items-center gap-3 px-4 py-2 text-sm text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
        >
            <MenuIcon icon=icon />
            <span>{children()}</span>
        </A>
    }
}

#[component]
fn menu_icon(icon: &'static str) -> impl IntoView {
    let path = match icon {
        "user" => "M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2M12 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z",
        "lock" => {
            "M19 11H5a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7a2 2 0 0 0-2-2zM7 11V7a5 5 0 0 1 10 0v4"
        }
        "logout" => "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9",
        _ => "M12 12m-10 0a10 10 0 1 0 20 0a10 10 0 1 0-20 0",
    };

    view! {
        <svg
            class="h-4 w-4 shrink-0"
            fill="none"
            viewBox="0 0 24 24"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
        >
            <path d=path />
        </svg>
    }
}
