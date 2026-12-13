use leptos::prelude::*;
use leptos_router::components::Outlet;

use crate::app::modules::init_modules;
use crate::app::providers::enabled_modules::EnabledModulesProvider;

use super::header::Header;
use super::sidebar::Sidebar;

#[component]
pub fn app_layout() -> impl IntoView {
    init_modules();
    #[cfg(feature = "ssr")]
    let initial_open = !crate::app::preferences::standalone_document()
        || !crate::app::preferences::request_preferences().sidebar_hidden;
    #[cfg(not(feature = "ssr"))]
    let initial_open = true;
    let (sidebar_open, set_sidebar_open) = signal(initial_open);

    let i18n = crate::use_admin_locale();

    view! {
        <EnabledModulesProvider>
            <div class="flex h-svh flex-col overflow-hidden bg-background text-foreground md:flex-row">
                // Native checkbox: independent of the desktop preference and usable without JS.
                <input id="admin-mobile-navigation-toggle" type="checkbox" class="peer sr-only md:hidden"
                    aria-controls="admin-navigation" />
                <label for="admin-mobile-navigation-toggle"
                    class="flex min-h-11 shrink-0 cursor-pointer items-center gap-2 border-b border-border px-4 text-sm font-medium peer-focus-visible:ring-2 peer-focus-visible:ring-inset peer-focus-visible:ring-ring md:hidden">
                    <span aria-hidden="true">"☰"</span>
                    {move || i18n.translate("app.nav.toggleSidebar")}
                </label>
                <div class="hidden min-h-0 shrink-0 max-md:peer-checked:block md:contents">
                    <Sidebar sidebar_open=sidebar_open />
                </div>
                <div class="flex min-h-0 min-w-0 flex-1 flex-col">
                    <Header sidebar_open=sidebar_open set_sidebar_open=set_sidebar_open />
                    <main class="min-h-0 flex-1 overflow-y-auto">
                        <Outlet />
                    </main>
                </div>
            </div>
        </EnabledModulesProvider>
    }
}
