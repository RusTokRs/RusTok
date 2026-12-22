use leptos::context::Provider;
use leptos::prelude::*;
use leptos_router::SsrMode;
use leptos_router::components::{A, ParentRoute, Redirect, Route, Router, Routes};
use leptos_router::path;
use leptos_ui_routing::{AdminRouteMount, mounted_href};
use rustok_auth_ui::model::ProtectedRouteStatus;
use rustok_auth_ui::ui::leptos::components::ProtectedRoute;
use rustok_auth_ui::ui::leptos::context::AuthProvider;

use crate::AdminLocaleProvider;
use crate::app::providers::enabled_modules::ModuleGuard;
use crate::pages::{
    dashboard::Dashboard, design_system::DesignSystemPage, installer::InstallerPage,
    module_admin::ModuleAdminPage, modules::Modules, not_found::NotFound,
};
use crate::shared::ui::LanguageToggle;
use crate::widgets::app_shell::AppLayout;
use rustok_auth_admin::{
    AcceptInvite, Login, OAuthAppsPage, Profile, Register, ResetPassword, Security, UserDetails,
    Users, VerifyEmail,
};

#[component]
fn AdminLogin() -> impl IntoView {
    let locale = crate::app::providers::locale::use_admin_locale();
    let interface_locale = Signal::derive(move || locale.current().as_str().to_owned());
    view! { <Login interface_locale=interface_locale language_toggle=|| view! { <LanguageToggle /> } /> }
}

#[component]
fn AuthRouteLocale(children: ChildrenFn) -> impl IntoView {
    let i18n = crate::app::providers::locale::use_admin_locale();
    move || {
        let children = children.clone();
        let route = rustok_ui_core::UiRouteContext {
            locale: Some(i18n.current().as_str().to_owned()),
            ..Default::default()
        };
        view! { <Provider value=route>{children()}</Provider> }
    }
}

#[component]
fn AdminUserDetails() -> impl IntoView {
    use crate::app::modules::AdminPageLookup;
    use crate::app::modules::lookup_page_for_route_segment;
    use crate::app::providers::enabled_modules::use_enabled_modules;
    use rustok_ui_core::{RBAC_ADMIN_ROUTE_SEGMENT, UiRouteContext};

    let modules = use_enabled_modules();
    let base =
        mounted_href(&UiRouteContext::default().admin_module_route_base(RBAC_ADMIN_ROUTE_SEGMENT));
    let role_history_route = Signal::derive(move || {
        modules.with(|enabled| {
            matches!(
                lookup_page_for_route_segment(RBAC_ADMIN_ROUTE_SEGMENT, Some(enabled)),
                AdminPageLookup::Found(_)
            )
            .then(|| base.clone())
        })
    });
    view! { <UserDetails role_history_route=role_history_route /> }
}

#[component]
fn AdminProtectedRoute() -> impl IntoView {
    let locale = crate::app::providers::locale::use_admin_locale();
    let auth = rustok_auth_ui::ui::leptos::hooks::use_auth();
    let fallback = Callback::new(move |status| {
        use ProtectedRouteStatus::*;
        let key = match status {
            Checking => "app.auth.checking",
            SignIn => "app.auth.sign_in_required",
            VerifyEmail => "app.auth.verify_required",
            Unconfirmed => "app.auth.unconfirmed",
            SignOutUnconfirmed(Some(_)) => "app.auth.sign_out_unconfirmed",
            SignOutUnconfirmed(None) => "app.auth.sign_out_not_retryable",
            // The Auth-owned guard mounts the protected outlet in this state.
            Admitted => return ().into_any(),
        };
        view! {
            <main class="grid min-h-screen place-items-center px-6">
                <div class="grid max-w-md gap-4 text-center">
                    <p role="status">{move || locale.translate(key)}</p>
                    {match status {
                        SignOutUnconfirmed(Some(scope)) => {
                            let auth = auth.clone();
                            view! {
                                <rustok_ui_leptos::Button
                                    on_click=Box::new(move || {
                                        let auth = auth.clone();
                                        leptos::task::spawn_local(async move {
                                            if let Err(error) = auth.retry_sign_out(scope).await {
                                                tracing::debug!(?error, "admin sign-out retry not confirmed");
                                            }
                                        });
                                    })
                                >
                                    {move || locale.translate("app.auth.retry_sign_out")}
                                </rustok_ui_leptos::Button>
                            }.into_any()
                        }
                        SignOutUnconfirmed(None) | SignIn => view! {
                            <A href=mounted_href("/login") attr:class="text-primary underline">
                                {move || locale.translate("app.auth.sign_in")}
                            </A>
                        }.into_any(),
                        VerifyEmail => view! {
                            <A href=mounted_href("/verify-email") attr:class="text-primary underline">
                                {move || locale.translate("app.auth.verify_email")}
                            </A>
                        }.into_any(),
                        Unconfirmed => view! {
                            <div class="flex flex-wrap justify-center gap-4">
                                <a href="" rel="external" class="text-primary underline">
                                    {move || locale.translate("app.auth.reload")}
                                </a>
                                <A href=mounted_href("/login") attr:class="text-primary underline">
                                    {move || locale.translate("app.auth.sign_in")}
                                </A>
                            </div>
                        }.into_any(),
                        _ => ().into_any(),
                    }}
                </div>
            </main>
        }
        .into_any()
    });

    view! { <ProtectedRoute fallback=fallback /> }
}

#[component]
pub fn App() -> impl IntoView {
    // Only the embedded browser build sets this. The standalone host keeps
    // its original root routes, independently of where it serves assets.
    let mount = use_context::<AdminRouteMount>().map_or_else(
        || {
            if cfg!(target_arch = "wasm32") {
                option_env!("RUSTOK_ADMIN_ROUTE_BASE")
                    .unwrap_or("")
                    .trim_end_matches('/')
            } else {
                ""
            }
        },
        |mount| mount.0,
    );
    provide_context(AdminRouteMount(mount));

    view! {
        <AdminLocaleProvider>
            <AuthProvider>
                <Router base=mount>
                    <Routes fallback=|| view! { <NotFound /> }>
                        <Route path=path!("/login") view=AdminLogin />
                        <Route path=path!("/register") view=|| view! { <Register language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/accept-invite") view=|| view! { <AcceptInvite language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/reset") view=|| view! { <ResetPassword language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/reset-password") view=|| view! { <ResetPassword language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/verify-email") view=|| view! { <VerifyEmail language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/install") view=InstallerPage />

                        <ParentRoute path=path!("") view=AdminProtectedRoute>
                            // The layout resolves module availability for every surface it wraps:
                            // the sidebar renders the module navigation and `ModuleGuard` reads the
                            // same decision. The default mode (`OutOfOrder`) streams that
                            // `Suspense` as a fallback plus a `<template>` that a script swaps in,
                            // and this host serves no script, so the decision has to be in the
                            // document. Declaring the mode on the layout route covers every child:
                            // a route listing takes the most restrictive mode of its ancestors.
                            // See DECISIONS/2026-11-13-standalone-admin-editor-delivery.md.
                            <ParentRoute path=path!("") view=AppLayout ssr=SsrMode::Async>
                                <Route path=path!("/dashboard") view=Dashboard />
                                <Route path=path!("/profile") view=|| view! {
                                    <ModuleGuard slug="auth"><Profile language_toggle=|| view! { <LanguageToggle /> } /></ModuleGuard>
                                } />
                                <Route path=path!("/security") view=|| view! {
                                    <ModuleGuard slug="auth"><AuthRouteLocale><Security /></AuthRouteLocale></ModuleGuard>
                                } />
                                <Route path=path!("/modules/iggy-connector") view=|| view! { <Redirect path="/modules/events/connector" /> } />
                                <Route path=path!("/modules/:module_slug") view=ModuleAdminPage />
                                <Route
                                    path=path!("/modules/:module_slug/*module_path")
                                    view=ModuleAdminPage
                                />
                                <Route path=path!("/modules") view=Modules />
                                <Route path=path!("/users") view=|| view! {
                                    <ModuleGuard slug="auth"><AuthRouteLocale><Users /></AuthRouteLocale></ModuleGuard>
                                } />
                                <Route path=path!("/users/:id") view=|| view! {
                                    <ModuleGuard slug="auth"><AuthRouteLocale><AdminUserDetails /></AuthRouteLocale></ModuleGuard>
                                } />
                                <Route path=path!("/apps") view=|| view! {
                                    <ModuleGuard slug="auth"><AuthRouteLocale><OAuthAppsPage /></AuthRouteLocale></ModuleGuard>
                                } />
                                <Route path=path!("/ai") view=|| view! { <Redirect path="/modules/ai" /> } />
                                <Route path=path!("/ai/diagnostics") view=|| view! { <Redirect path="/modules/ai/diagnostics" /> } />
                                <Route path=path!("/mcp") view=rustok_mcp_admin::McpAdminRoute />
                                <Route
                                    path=path!("/workflows")
                                    view=|| view! { <Redirect path="/modules/workflow" /> }
                                />
                                <Route
                                    path=path!("/workflows/:id")
                                    view=|| view! { <Redirect path="/modules/workflow" /> }
                                />
                                <Route path=path!("/email") view=|| view! { <Redirect path="/modules/email" /> } />
                                <Route path=path!("/cache") view=|| view! { <Redirect path="/modules/cache" /> } />
                                <Route path=path!("/design-system") view=DesignSystemPage />
                                <Route path=path!("/events") view=|| view! { <Redirect path="/modules/events" /> } />
                                <Route path=path!("") view=Dashboard />
                            </ParentRoute>
                        </ParentRoute>

                        <Route path=path!("/*") view=NotFound />
                    </Routes>
                </Router>
            </AuthProvider>
        </AdminLocaleProvider>
    }
}
