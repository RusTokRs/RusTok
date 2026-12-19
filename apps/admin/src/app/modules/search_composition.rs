use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_product_admin::fetch_catalog_search_options;
use rustok_search_admin::{SearchAdmin, SearchCatalogFilterOption};
use rustok_ui_core::UiRouteContext;

use crate::app::providers::enabled_modules::use_is_module_enabled;

#[component]
pub fn SearchAdminComposition() -> impl IntoView {
    let token = use_token();
    let tenant_slug = use_tenant();
    let product_enabled = use_is_module_enabled("product");
    let locale = use_context::<UiRouteContext>()
        .and_then(|context| context.locale)
        .unwrap_or_default();
    // A `Resource`, not a `LocalResource`: this renders inside the module route, which is served
    // `Async`, and a `LocalResource` is `pending()` on the server, so the search surface received
    // empty filter options instead of the catalog's.
    let catalog_options = Resource::new(
        {
            let locale = locale.clone();
            move || {
                (
                    (product_enabled.get(), token.get(), tenant_slug.get()),
                    locale.clone(),
                )
            }
        },
        move |((product_enabled, token, tenant_slug), locale): (
            (bool, Option<String>, Option<String>),
            String,
        )| async move {
            if !product_enabled || locale.trim().is_empty() {
                return Ok(Default::default());
            }

            fetch_catalog_search_options(token, tenant_slug, locale).await
        },
    );

    let warning = crate::i18n::t(
        Some(&locale),
        "app.search.catalogUnavailable",
        "Catalog filter suggestions are unavailable. Manual filters still work.",
    );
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
                        <SearchAdmin
                            category_options=category_options
                            attribute_options=attribute_options
                        />
                    }
                })
            }}
        </Suspense>
    }
}
