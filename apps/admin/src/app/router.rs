use leptos::prelude::*;
use leptos_router::SsrMode;
use leptos_router::components::{ParentRoute, Redirect, Route, Router, Routes};
use leptos_router::path;
use leptos_ui_routing::AdminRouteMount;
use rustok_auth_ui::ui::leptos::components::ProtectedRoute;
use rustok_auth_ui::ui::leptos::context::AuthProvider;

use crate::AdminLocaleProvider;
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
pub fn App() -> impl IntoView {
    // Only the embedded browser build sets this. The standalone host keeps
    // its original root routes, independently of where it serves assets.
    let mount = if cfg!(target_arch = "wasm32") {
        option_env!("RUSTOK_ADMIN_ROUTE_BASE")
            .unwrap_or("")
            .trim_end_matches('/')
    } else {
        ""
    };
    provide_context(AdminRouteMount(mount));

    view! {
        <AdminLocaleProvider>
            <AuthProvider>
                <Router base=mount>
                    <Routes fallback=|| view! { <NotFound /> }>
                        <Route path=path!("/login") view=|| view! { <Login language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/register") view=|| view! { <Register language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/accept-invite") view=|| view! { <AcceptInvite language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/reset") view=|| view! { <ResetPassword language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/reset-password") view=|| view! { <ResetPassword language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/verify-email") view=|| view! { <VerifyEmail language_toggle=|| view! { <LanguageToggle /> } /> } />
                        <Route path=path!("/install") view=InstallerPage />

                        <ParentRoute path=path!("") view=ProtectedRoute>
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
                                <Route path=path!("/profile") view=|| view! { <Profile language_toggle=|| view! { <LanguageToggle /> } /> } />
                                <Route path=path!("/security") view=Security />
                                <Route path=path!("/modules/iggy-connector") view=|| view! { <Redirect path="/modules/events/connector" /> } />
                                <Route path=path!("/modules/:module_slug") view=ModuleAdminPage />
                                <Route
                                    path=path!("/modules/:module_slug/*module_path")
                                    view=ModuleAdminPage
                                />
                                <Route path=path!("/modules") view=Modules />
                                <Route path=path!("/users") view=Users />
                                <Route path=path!("/users/:id") view=UserDetails />
                                <Route path=path!("/apps") view=OAuthAppsPage />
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
