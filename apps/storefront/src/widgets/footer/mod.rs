use leptos::prelude::*;

#[component]
pub fn Footer(
    tagline: String,
    navigation_views: Vec<AnyView>,
    #[prop(optional_no_strip)] default_navigation: Option<AnyView>,
) -> impl IntoView {
    view! {
        <footer id="contact" class="mt-20 border-t border-border bg-card/40 py-12">
            <div class="container-app px-4 sm:px-6 space-y-6">
                <p class="text-lg font-bold text-foreground">"Rus"<span class="text-primary">"ToK"</span></p>
                <p class="text-sm text-muted-foreground">{tagline}</p>
                {navigation_views}
                {default_navigation}
            </div>
        </footer>
    }
}
