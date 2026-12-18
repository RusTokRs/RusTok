use leptos::prelude::*;
use leptos_ui_routing::read_route_query_value;
use rustok_ui_core::UiRouteContext;

use crate::{core::ProductCatalogRoute, i18n::t, transport};

#[component]
pub(super) fn ProductCatalogSearchView() -> impl IntoView {
    let context = use_context::<UiRouteContext>().unwrap_or_default();
    let read = |key| read_route_query_value(&context, key).unwrap_or_default();
    let route = ProductCatalogRoute::parse(
        &read("q"),
        &read("page"),
        &read("in_stock"),
        &read("sku_facets"),
        &read("sku_axes"),
    );
    let base = context.module_route_base("search");
    let locale = context.locale.as_deref();
    let title = t(locale, "search.catalog.title", "Search products");
    let query_label = t(locale, "search.catalog.query", "Product query");
    let stock_label = t(locale, "search.catalog.inStock", "In stock");
    let submit = t(locale, "search.form.submit", "Search");
    let total_label = t(locale, "search.catalog.total", "Products found");
    let facet_label = t(locale, "search.catalog.options", "Product options");
    let prev_label = t(locale, "search.catalog.previous", "Previous page");
    let next_label = t(locale, "search.catalog.next", "Next page");
    let no_results = t(locale, "search.results.noResultsTitle", "No results");
    let loading = t(locale, "search.catalog.loading", "Searching…");
    let unavailable = t(
        locale,
        "search.error.loadResults",
        "Search is temporarily unavailable",
    );
    let retry = t(locale, "search.error.tryAgain", "Try again in a moment.");
    let route_for_request = route.clone();
    let locale_for_request = context.locale.clone();
    let form_action = base.clone();
    let results = Resource::new_blocking(
        move || (route_for_request.clone(), locale_for_request.clone()),
        move |(route, locale)| async move {
            match route.request() {
                Some(input) => transport::fetch_product_catalog(input, locale)
                    .await
                    .map(Some)
                    .map_err(|_| ()),
                None => Ok(None),
            }
        },
    );

    view! {
        <section class="rounded-3xl border border-border bg-card p-6">
            <h2 class="text-2xl font-semibold">{title}</h2>
            <form method="get" action=form_action class="mt-4 flex flex-wrap items-center gap-3">
                <input type="hidden" name="scope" value="catalog" />
                <input type="hidden" name="sku_facets" value=route.facet_axes.join(",") />
                <input type="hidden" name="sku_axes" value=route.axis_terms() />
                <label>{query_label}" " <input type="search" name="q" value=route.query.clone() maxlength="256" /></label>
                <label><input type="checkbox" name="in_stock" value="true" checked=route.in_stock_only />" "{stock_label}</label>
                <button type="submit">{submit}</button>
            </form>
            <Suspense fallback=move || view! { <p role="status">{loading.clone()}</p> }>
                {move || results.get().map(|response| match response {
                    Ok(None) => ().into_any(),
                    Err(()) => view! { <div role="alert"><p>{unavailable.clone()}</p><p>{retry.clone()}</p></div> }.into_any(),
                    Ok(Some(page)) => {
                        let previous = route.previous_href(&base);
                        let next = route.next_href(&base, page.total);
                        let items = if page.items.is_empty() {
                            view! { <p>{no_results.clone()}</p> }.into_any()
                        } else {
                            view! { <ul>{page.items.into_iter().map(|item| view! {
                                <li><a href=item.url>{item.title}</a></li>
                            }).collect_view()}</ul> }.into_any()
                        };
                        let facets = page.axis_facets.into_iter().filter_map(|facet| {
                            let axis = facet.name.strip_prefix("axis:")?;
                            let links = facet.buckets.into_iter().map(|bucket| {
                                let href = route.toggle_axis(axis, &bucket.value).href(&base);
                                let label = bucket.label.unwrap_or(bucket.value);
                                view! { <li><a href=href>{format!("{label} ({})", bucket.count)}</a></li> }
                            }).collect_view();
                            Some(view! { <ul aria-label=facet_label.clone()>{links}</ul> })
                        }).collect_view();
                        view! {
                            <div class="mt-4 space-y-4">
                                <output aria-label=total_label.clone()>{page.total}</output>
                                {items}
                                {facets}
                                <div class="flex gap-4">
                                    {previous.map(|href| view! { <a href=href>{prev_label.clone()}</a> })}
                                    {next.map(|href| view! { <a href=href>{next_label.clone()}</a> })}
                                </div>
                            </div>
                        }.into_any()
                    }
                })}
            </Suspense>
        </section>
    }
}
