use leptos::prelude::*;
use leptos_router::components::A;
use leptos_ui_routing::mounted_href;

use crate::use_admin_locale;

/// Mark a host-owned missing route without changing browser-only rendering.
pub(crate) fn mark_route_not_found() {
    #[cfg(feature = "ssr")]
    if let Some(response) = use_context::<leptos_axum::ResponseOptions>() {
        response.set_status(axum::http::StatusCode::NOT_FOUND);
    }
}

#[component]
pub fn NotFound() -> impl IntoView {
    mark_route_not_found();
    let i18n = use_admin_locale();

    view! {
        <section class="flex min-h-screen items-center justify-center bg-background">
            <div class="grid gap-4 rounded-xl border border-border bg-card p-10 text-center shadow-md">
                <h1 class="text-5xl font-semibold text-card-foreground">"404"</h1>
                <p class="text-muted-foreground">{move || i18n.translate("app.notFound.text")}</p>
                <div class="flex justify-center">
                    <A href=mounted_href("/dashboard") attr:class="inline-flex h-9 items-center justify-center rounded-md bg-primary px-4 text-sm font-medium text-primary-foreground hover:bg-primary/90">
                        {move || i18n.translate("app.notFound.back")}
                    </A>
                </div>
            </div>
        </section>
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[test]
    fn missing_route_sets_http_status_when_rendering_on_the_server() {
        let owner = Owner::new();
        let response = leptos_axum::ResponseOptions::default();
        owner.with(|| {
            provide_context(response.clone());
            mark_route_not_found();
        });
        assert_eq!(
            response.0.read().expect("response options lock").status,
            Some(axum::http::StatusCode::NOT_FOUND)
        );
    }
}
