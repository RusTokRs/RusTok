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
    let current_user = use_current_user();

    view! {
        <details class="relative group">
            <summary
                class="flex cursor-pointer list-none items-center gap-2 rounded-lg p-2 transition-colors hover:bg-accent"
            >
                <span class="flex h-8 w-8 items-center justify-center rounded-full bg-primary">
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
                </span>
                <span class="hidden text-left md:block">
                    <span class="block text-sm font-medium text-foreground">
                        {move || {
                            current_user
                                .get()
                                .and_then(|u| u.name.clone())
                                .unwrap_or_else(|| i18n.translate("app.menu.defaultUser").to_string())
                        }}
                    </span>
                    <span class="block text-xs text-muted-foreground">
                        {move || {
                            current_user
                                .get()
                                .map(|u| u.role.clone())
                                .unwrap_or_else(|| "user".to_string())
                        }}
                    </span>
                </span>
                <Icon name=IconName::ChevronDown class="h-4 w-4 text-muted-foreground group-open:rotate-180" />
            </summary>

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
                    <LogoutAction />
                </div>
            </div>
        </details>
    }
}

#[component]
fn LogoutAction() -> impl IntoView {
    #[cfg(feature = "ssr")]
    if use_context::<rustok_ui_transport::UiTransportPath>()
        == Some(rustok_ui_transport::UiTransportPath::Graphql)
    {
        return view! { <StandaloneLogoutForm /> }.into_any();
    }
    let i18n = use_admin_locale();
    let auth = use_auth();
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

    view! {
        <div>
            {move || {
                let scope = logout_scope.get();
                view! {
                    <button
                        type="button"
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
    }
    .into_any()
}

#[cfg(feature = "ssr")]
#[component]
fn StandaloneLogoutForm() -> impl IntoView {
    use rustok_auth_ui::core::{canonical_session_id, session_id_from_access_token};
    use rustok_auth_ui::ui::leptos::ssr::ADMIN_SIGN_OUT_FORM_PATH;

    let i18n = use_admin_locale();
    let auth = use_auth();
    let target = if auth.client_scope().is_ready() {
        auth.session().get().and_then(|session| {
            let id = session_id_from_access_token(&session.token)?;
            canonical_session_id(&id).then_some((session.tenant, id))
        })
    } else {
        None
    };
    match target {
        Some((tenant, id)) => view! {
            <form method="post" action=ADMIN_SIGN_OUT_FORM_PATH>
                <input type="hidden" name="tenant" value=tenant />
                <input type="hidden" name="expected_session_id" value=id />
                <button type="submit"
                    class="flex w-full items-center gap-3 px-4 py-2 text-sm text-destructive transition-colors hover:bg-destructive/10">
                    <MenuIcon icon="logout" />
                    <span>{move || i18n.translate("app.menu.signOut")}</span>
                </button>
            </form>
        }.into_any(),
        None => view! {
            <p role="alert" class="px-4 py-2 text-sm text-destructive">
                {move || i18n.translate("app.auth.unconfirmed")}
            </p>
        }.into_any(),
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
