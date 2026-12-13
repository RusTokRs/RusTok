use leptos::prelude::*;
use rustok_product_storefront::fetch_catalog_search_options;
use rustok_search_storefront::{SearchCatalogFilterOption, SearchView};
use rustok_ui_core::UiRouteContext;

use crate::shared::context::enabled_modules::use_is_module_enabled;

#[component]
pub fn SearchStorefrontComposition() -> impl IntoView {
    let product_enabled = use_is_module_enabled("product");
    let locale = use_context::<UiRouteContext>()
        .and_then(|context| context.locale)
        .unwrap_or_default();
    let catalog_options = Resource::new_blocking(
        {
            let locale = locale.clone();
            move || (product_enabled.get(), locale.clone())
        },
        move |(enabled, locale)| async move {
            if !enabled || locale.trim().is_empty() {
                return Ok(Default::default());
            }
            fetch_catalog_search_options(locale).await
        },
    );

    let warning = crate::shared::local::message(&locale, "header.search.catalogUnavailable");
    view! {
        <Suspense fallback=|| view! { <div aria-busy="true" class="h-12 animate-pulse rounded-lg bg-muted"></div> }>
            {move || {
                let warning = warning.clone();
                Suspend::new(async move {
                    let (options, failed) = match catalog_options.await {
                        Ok(options) => (options, false),
                        Err(_) => (Default::default(), true),
                    };
                    let category_options = options.category_options.into_iter().map(|option| SearchCatalogFilterOption {
                        value: option.value,
                        label: option.label,
                    }).collect();
                    let attribute_options = options.attribute_options.into_iter().map(|option| SearchCatalogFilterOption {
                        value: option.value,
                        label: option.label,
                    }).collect();

                    view! {
                        {failed.then(|| view! { <p role="status" class="mb-3 text-sm text-muted-foreground">{warning}</p> })}
                        <SearchView
                            category_options=category_options
                            attribute_options=attribute_options
                        />
                    }
                })
            }}
        </Suspense>
    }
}
