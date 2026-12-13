use leptos::prelude::*;
use leptos_router::components::A;
use leptos_ui_routing::mounted_href;

use crate::use_admin_locale;

#[component]
pub fn NotFound() -> impl IntoView {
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
