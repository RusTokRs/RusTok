use leptos::prelude::*;

#[component]
pub fn HomePage(
    hero_title: String,
    hero_subtitle: String,
    cta_primary: String,
    cta_secondary: String,
    catalog_href: Option<String>,
    story_title: String,
    story_body: String,
    after_hero_views: Vec<AnyView>,
    after_catalog_views: Vec<AnyView>,
    before_footer_views: Vec<AnyView>,
) -> impl IntoView {
    view! {
        <main class="space-y-16">
            <section id="home" class="container-app px-4 py-16 sm:px-6 lg:py-24">
                <div class="max-w-3xl space-y-6">
                    <h1 class="text-4xl sm:text-5xl font-extrabold text-foreground">{hero_title}</h1>
                    <p class="text-lg text-muted-foreground">{hero_subtitle}</p>
                    <div class="flex flex-wrap items-center gap-4">
                        {catalog_href.map(|href| view! {
                            <a href=href class="rounded-xl bg-primary px-6 py-3 text-sm font-semibold text-primary-foreground">{cta_primary}</a>
                        })}
                        <a href="#about" class="rounded-xl border border-border px-6 py-3 text-sm font-semibold">{cta_secondary}</a>
                    </div>
                </div>
            </section>

            {after_hero_views.into_iter().collect_view()}

            // The owner packages supply catalog and other content. The host
            // does not manufacture products, ratings, prices or promotions.
            {after_catalog_views.into_iter().collect_view()}

            <section id="about" class="container-app px-4 sm:px-6">
                <div class="rounded-2xl border border-border bg-card p-8 space-y-3">
                    <h2 class="text-2xl font-bold text-card-foreground">{story_title}</h2>
                    <p class="text-muted-foreground">{story_body}</p>
                </div>
            </section>

            {before_footer_views.into_iter().collect_view()}
        </main>
    }
}
