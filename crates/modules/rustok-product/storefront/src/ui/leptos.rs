use crate::catalog_controls::{
    build_catalog_facet_labels, build_catalog_list_input, build_catalog_search_labels,
    normalize_sort_by, normalize_sort_direction, serialize_attribute_filters,
};
use crate::core::{
    CatalogCategoryNavigation, CatalogFacetFiltersViewModel, build_catalog_category_navigation,
    build_catalog_facet_codes, build_catalog_facet_filters_view_model,
    build_catalog_rail_view_model, build_fetch_request, build_product_catalog_rail_labels,
    build_selected_product_empty_view_model, build_selected_product_view_model,
    build_shell_view_model, build_transport_error_dom_evidence, catalog_numbered_pages,
    catalog_page_href, catalog_page_targets, catalog_pagination_labels, parse_catalog_page,
    resolve_route_segment,
};
use crate::i18n::t;
use crate::model::{ProductDetail, ProductList};
use crate::transport;
use leptos::prelude::*;
use leptos_ui_routing::read_route_query_value;
use rustok_ui::{ButtonVariant, Size, button_classes};
use rustok_ui_core::{UiBreadcrumb, UiRouteContext, apply_ui_query_pairs};
use rustok_ui_leptos::{Button, Card, CardContent, Icon, IconName, Input};

/// Optional document-host decoration, called only for a verified category
/// after the Product listing succeeds. It never owns Product data or controls.
#[derive(Clone)]
pub struct CatalogCategoryDecoration(pub ChildrenFn);

#[component]
pub fn ProductView() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let route_input = match crate::core::buyer::route_input(&route_context) {
        Ok(input) => input,
        Err(_) => {
            let locale = route_context.locale.as_deref();
            let msg =
                crate::core::buyer::error_message(crate::core::buyer::BuyerError::Request, locale);
            let labels = crate::core::buyer::labels(locale);
            let href = crate::core::buyer::reset_href(&route_context);
            return view! {
                <rustok_ui_leptos::Alert>{msg}</rustok_ui_leptos::Alert>
                <a class="text-sm underline" href=href>{labels.reset}</a>
            }
            .into_any();
        }
    };
    let mut catalog_input = build_catalog_list_input(
        read_route_query_value(&route_context, "search"),
        read_route_query_value(&route_context, "category_id"),
        read_route_query_value(&route_context, "sort_by"),
        read_route_query_value(&route_context, "sort_direction"),
        read_route_query_value(&route_context, "attribute_filters"),
    )
    .with_currency_code(read_route_query_value(&route_context, "currency"));
    catalog_input.per_page = crate::core::catalog_page_size(route_context.query_value("per_page"));
    let per_page_field = crate::core::catalog_page_size_field(catalog_input.per_page).1;
    let tag_id = match crate::catalog_controls::parse_catalog_tag_id(
        route_context.query_value("tag_id"),
    ) {
        Ok(tag_id) => tag_id,
        Err(_) => {
            let locale = route_input.locale.as_deref();
            let label = t(
                locale,
                "product-list-invalid-tag",
                "This tag filter is invalid.",
            );
            let clear = t(locale, "product-list-remove-tag", "Remove tag");
            let base = route_context.module_route_base(
                resolve_route_segment(route_context.route_segment.as_deref()).as_str(),
            );
            let href = crate::core::catalog_list_retry_href(&base, &catalog_input, 1);
            return view! {
                <div class="space-y-2">
                    <rustok_ui_leptos::Alert>{label}</rustok_ui_leptos::Alert>
                    <a href=href class=button_classes(ButtonVariant::Outline, Size::Sm, None)>{clear}</a>
                </div>
            }.into_any();
        }
    };
    catalog_input.tag_id = tag_id;
    let brand_id = match crate::catalog_controls::parse_catalog_brand_id(
        route_context.query_value("brand_id"),
    ) {
        Ok(brand_id) => brand_id,
        Err(_) => {
            let locale = route_input.locale.as_deref();
            let label = t(
                locale,
                "product-list-invalid-brand",
                "This brand filter is invalid.",
            );
            let clear = t(locale, "product-list-remove-brand", "Remove brand");
            let base = route_context.module_route_base(
                resolve_route_segment(route_context.route_segment.as_deref()).as_str(),
            );
            let href = crate::core::catalog_list_retry_href(&base, &catalog_input, 1);
            return view! {
                <div class="space-y-2">
                    <rustok_ui_leptos::Alert>{label}</rustok_ui_leptos::Alert>
                    <a href=href class=button_classes(ButtonVariant::Outline, Size::Sm, None)>{clear}</a>
                </div>
            }.into_any();
        }
    };
    catalog_input.brand_id = brand_id;
    catalog_input.probe_price_filter =
        route_input.product_id.is_none() && route_input.handle.is_none();
    if catalog_input.probe_price_filter {
        let Ok((min, max)) = crate::core::catalog_route_price_range(
            &route_context,
            catalog_input.currency_code.as_deref(),
        ) else {
            let base = route_context.module_route_base(
                resolve_route_segment(route_context.route_segment.as_deref()).as_str(),
            );
            let href = crate::core::clear_catalog_price_href(&base, &catalog_input);
            let locale = route_input.locale.as_deref();
            let invalid = t(
                locale,
                "product-list-price-invalid",
                "Enter a valid price range and currency.",
            );
            let clear = t(locale, "product-list-price-clear", "Clear price range");
            return view! {
                <div class="space-y-2">
                    <rustok_ui_leptos::Alert>{invalid}</rustok_ui_leptos::Alert>
                    <a href=href class=button_classes(ButtonVariant::Outline, Size::Sm, None)>
                        {clear}
                    </a>
                </div>
            }
            .into_any();
        };
        catalog_input.min_price = min;
        catalog_input.max_price = max;
    }
    let sidebar_min_price = catalog_input.min_price.clone();
    let sidebar_max_price = catalog_input.max_price.clone();
    let current_brand_id = brand_id.map(|id| id.to_string());
    let current_tag_id = tag_id.map(|id| id.to_string());
    let control_labels = build_catalog_search_labels(route_input.locale.as_deref());
    let current_search = catalog_input.search.clone().unwrap_or_default();
    let current_category_id = catalog_input.category_id.clone().unwrap_or_default();
    let current_attribute_filters =
        serialize_attribute_filters(catalog_input.attribute_filters.as_slice());
    let current_sort_by = catalog_input
        .sort_by
        .clone()
        .unwrap_or_else(|| "published_at".to_string());
    let current_sort_direction = catalog_input
        .sort_direction
        .clone()
        .unwrap_or_else(|| "desc".to_string());
    let options_locale = route_input.locale.clone().unwrap_or_default();
    let facet_route_base = route_context
        .module_route_base(resolve_route_segment(route_context.route_segment.as_deref()).as_str());
    let list_view = crate::core::catalog_list_view(&route_context);
    let brand_search = crate::core::catalog_brand_search(route_context.query_value("brand_search"));
    let brand_base = facet_route_base.clone();
    let facet_route_base = apply_ui_query_pairs(
        &facet_route_base,
        &[
            ("brand_search", brand_search.clone()),
            ("view", list_view.then(|| "list".to_owned())),
            ("per_page", per_page_field.clone()),
        ],
    );
    let page = parse_catalog_page(route_context.query_value("page"));
    let catalog_only = route_input.product_id.is_none() && route_input.handle.is_none();
    let catalog_return_href = StoredValue::new((!catalog_only).then(|| {
        let mut fields = crate::core::catalog_navigation_fields(&route_context, &catalog_input);
        fields.push(crate::core::catalog_navigation_page(page));
        let route_segment = resolve_route_segment(route_context.route_segment.as_deref());
        let path = route_context.module_route_base(route_segment.as_str());
        apply_ui_query_pairs(&format!("{path}#product-results"), &fields)
    }));
    let price_panel_context = StoredValue::new((
        brand_base.clone(),
        catalog_input.clone(),
        brand_search.clone(),
        route_input.locale.clone(),
    ));
    let brand_directory_context = StoredValue::new((
        brand_base,
        catalog_input.clone(),
        brand_search.clone(),
        route_input.locale.clone(),
    ));
    let brand_directory = Resource::new(
        move || {
            brand_directory_context
                .with_value(|(_, _, search, locale)| (locale.clone(), search.clone()))
        },
        move |(locale, search)| async move {
            if catalog_only {
                transport::fetch_catalog_brands(locale, search).await
            } else {
                Ok(None)
            }
        },
    );
    let facet_labels = build_catalog_facet_labels(route_input.locale.as_deref());
    let filters_label = facet_labels.title.clone();
    let reset_label = facet_labels.clear_label.clone();
    let reset_href = (catalog_input.search.is_some()
        || catalog_input.category_id.is_some()
        || !catalog_input.attribute_filters.is_empty()
        || current_sort_by != "published_at"
        || current_sort_direction != "desc")
        .then(|| {
            apply_ui_query_pairs(
                &facet_route_base,
                &[
                    ("currency", catalog_input.currency_code.clone()),
                    ("tag_id", current_tag_id.clone()),
                    ("brand_id", current_brand_id.clone()),
                    ("min_price", sidebar_min_price.clone()),
                    ("max_price", sidebar_max_price.clone()),
                ],
            )
        });
    let category_navigation_context = StoredValue::new((
        apply_ui_query_pairs(
            &facet_route_base,
            &[
                ("tag_id", current_tag_id.clone()),
                ("brand_id", current_brand_id.clone()),
                ("min_price", sidebar_min_price.clone()),
                ("max_price", sidebar_max_price.clone()),
            ],
        ),
        current_category_id.clone(),
        catalog_input.currency_code.clone(),
        route_input.locale.clone(),
    ));
    let show_category_navigation = !current_category_id.is_empty()
        && route_input.product_id.is_none()
        && route_input.handle.is_none();
    let category_decoration = StoredValue::new(
        use_context::<CatalogCategoryDecoration>()
            .filter(|_| tag_id.is_none() && brand_id.is_none()),
    );
    let facet_controls = catalog_input.clone();
    let support_controls = catalog_input.clone();
    let results_controls = StoredValue::new(catalog_input.clone());
    let catalog_options_resource = Resource::new_blocking(
        {
            let options_locale = options_locale.clone();
            move || options_locale.clone()
        },
        transport::fetch_catalog_search_options,
    );
    let catalog_facets_resource = Resource::new_blocking(
        move || (options_locale.clone(), support_controls.clone()),
        move |(locale, controls)| async move {
            // The category control shows its own options error. Facets have no codes
            // to request in that case; avoid showing the same error twice.
            let Ok(options) = catalog_options_resource.await else {
                return None;
            };
            let facet_codes = build_catalog_facet_codes(&options);
            if facet_codes.is_empty() {
                return None;
            }
            Some(transport::fetch_catalog_facets(locale, controls, facet_codes).await)
        },
    );
    let search_label = control_labels.search_label;
    let search_placeholder = control_labels.search_placeholder;
    let category_label = control_labels.category_label;
    let all_categories = control_labels.all_categories;
    let attribute_filters_label = control_labels.attribute_filters_label;
    let attribute_filters_placeholder = control_labels.attribute_filters_placeholder;
    let attribute_filters_help = control_labels.attribute_filters_help;
    let submit_label = control_labels.submit;
    let category_fallback_value = current_category_id.clone();
    let category_fallback_label = all_categories.clone();
    let category_options_selected = current_category_id.clone();
    let category_options_all_label = all_categories.clone();
    let currency = route_input.currency_code.clone();
    let region_id = route_input.region_id.clone();
    let price_list_id = route_input.price_list_id.clone();
    let channel_id = route_input.channel_id.clone();
    let channel_slug = route_input.channel_slug.clone();
    let quantity = route_input.quantity.map(|value| value.to_string());
    let shell = build_shell_view_model(route_input.locale.as_deref());
    let category_load_error = shell.load_error.clone();
    let facets_load_error = shell.load_error.clone();
    let detail_load_error = shell.load_error.clone();
    let back_to_catalog = t(
        route_input.locale.as_deref(),
        "product-list-backToCatalog",
        "Back to catalog",
    );
    let catalog_results = crate::core::catalog_results_title(route_input.locale.as_deref());
    let fetch_request = build_fetch_request(&route_input);

    let breadcrumb_route = StoredValue::new(route_context.clone());
    let price_failure_recovery = StoredValue::new(
        (catalog_input.min_price.is_some() || catalog_input.max_price.is_some()).then(|| {
            (
                crate::core::clear_catalog_price_href(&facet_route_base, &catalog_input),
                t(
                    route_input.locale.as_deref(),
                    "product-list-price-clear",
                    "Clear price range",
                ),
            )
        }),
    );
    let catalog_retry = StoredValue::new(
        (route_input.product_id.is_none() && route_input.handle.is_none()).then(|| {
            (
                crate::core::catalog_list_retry_href(&facet_route_base, &catalog_input, page),
                t(
                    route_input.locale.as_deref(),
                    "product-shop-retry",
                    "Try again",
                ),
                crate::core::clear_catalog_brand_href(&facet_route_base, &catalog_input).map(
                    |href| {
                        (
                            href,
                            t(
                                route_input.locale.as_deref(),
                                "product-list-remove-brand",
                                "Remove brand",
                            ),
                        )
                    },
                ),
            )
        }),
    );
    let resource = Resource::new_blocking(
        move || (fetch_request.clone(), catalog_input.clone(), page),
        move |(request, controls, page)| async move {
            transport::fetch_products(request, controls, page).await
        },
    );

    let shell_title = shell.title;
    let ajax_catalog =
        cfg!(feature = "ssr") && route_input.product_id.is_none() && route_input.handle.is_none();
    let updating = t(
        route_input.locale.as_deref(),
        "product-list-ajax-updating",
        "Updating products…",
    );
    let update_failed = t(
        route_input.locale.as_deref(),
        "product-list-ajax-error",
        "Could not update the catalog. The previous results are still shown.",
    );
    let try_again = t(
        route_input.locale.as_deref(),
        "product-shop-retry",
        "Try again",
    );
    view! {
        <section data-product-catalog-navigation=ajax_catalog.then_some("true")
            class="rounded-[2rem] border border-border bg-card p-4 shadow-sm sm:p-6 lg:p-8">
            {ajax_catalog.then(|| view! {
                <p role="status" class="sr-only" data-product-catalog-pending=updating></p>
                <div role="alert" data-product-catalog-error="" hidden
                    class="mb-4 rounded-lg border border-destructive/30 p-3 text-sm text-foreground">
                    <p>{update_failed}</p>
                    <a href=facet_route_base.clone() data-product-catalog-link=""
                        class="mt-2 inline-block underline underline-offset-2">{try_again}</a>
                </div>
            })}
            <div class="space-y-3">
                <span class="inline-flex items-center rounded-full border border-border px-3 py-1 text-xs font-medium uppercase tracking-[0.2em] text-muted-foreground">{shell.badge}</span>
                <Suspense fallback=|| ()>
                    {move || {
                        let title = shell_title.clone();
                        Suspend::new(async move {
                            let navigation = if show_category_navigation {
                                catalog_options_resource.await.ok().and_then(|options| {
                                    category_navigation_context.with_value(|(base, category, currency, locale)| {
                                        build_catalog_category_navigation(
                                            base, category, currency.as_deref(), locale.as_deref(), &options.category_options,
                                        )
                                    })
                                })
                            } else {
                                None
                            };
                            match navigation {
                                Some(navigation) => {
                                    let decoration = category_decoration.get_value().map(|render| {
                                        view! {
                                            <Suspense fallback=|| ()>
                                                {move || {
                                                    let render = render.clone();
                                                    Suspend::new(async move {
                                                        resource.await.ok().map(|_| (render.0)())
                                                    })
                                                }}
                                            </Suspense>
                                        }.into_any()
                                    });
                                    view! { <CatalogCategoryHeader navigation decoration /> }.into_any()
                                }
                                None => view! { <h2 class="text-3xl font-semibold text-card-foreground">{title}</h2> }.into_any(),
                            }
                        })
                    }}
                </Suspense>
                <p class="max-w-3xl text-sm text-muted-foreground">{shell.subtitle}</p>
            </div>
            <Suspense fallback=|| view! { <div class="mt-6 h-48 animate-pulse rounded-2xl bg-muted"></div> }>
                {move || {
                    let load_error = detail_load_error.clone();
                    let back_to_catalog = back_to_catalog.clone();
                    Suspend::new(async move {
                        let Ok(data) = resource.await else {
                            // The catalog column reports the list failure once.
                            return ().into_any();
                        };
                        let has_product = data.selected_product.as_ref().is_ok_and(|product| product.is_some());
                        let primary = data.selected_product.as_ref().ok()
                            .and_then(|product| product.as_ref())
                            .and_then(|product| product.primary_category_id);
                        let category = if let Some(primary) = primary {
                            catalog_options_resource.await.ok().and_then(|options| {
                                breadcrumb_route.with_value(|route| crate::core::product_category_breadcrumb(
                                    route, primary, &options.category_options,
                                ))
                            })
                        } else {
                            None
                        };
                        // Resolve the initial observation in the document's own
                        // async read, before creating the buyer island. A nested
                        // buyer resource must not hold the in-order HTML stream open.
                        #[cfg(feature = "ssr")]
                        let initial_quote = match data.selected_product.as_ref() {
                            Ok(Some(product)) => {
                                let route = breadcrumb_route.get_value();
                                super::buyer::read_initial_quote(product, &route).await
                            }
                            _ => None,
                        };
                        #[cfg(not(feature = "ssr"))]
                        let initial_quote = None;
                        view! {
                            <div id="product-details" class="mt-6 scroll-mt-24 space-y-3">
                                {catalog_return_href.get_value().filter(|_| has_product).map(|href| view! {
                                    <a href=href rel="external" class="inline-flex rounded text-sm font-medium text-muted-foreground underline-offset-2 hover:text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">
                                        {back_to_catalog}
                                    </a>
                                })}
                                {match data.selected_product {
                                    Ok(product) => view! { <SelectedProductCard product category initial_quote /> }.into_any(),
                                    Err(error) => view! { <ProductTransportErrorMessage context=load_error error /> }.into_any(),
                                }}
                            </div>
                        }.into_any()
                    })
                }}
            </Suspense>
            <div data-product-catalog-controls=""
                class="mt-6 grid min-w-0 items-start gap-5 lg:grid-cols-[15rem_minmax(0,1fr)] xl:gap-6">
                <input type="checkbox" id="product-catalog-mobile-filters"
                    aria-controls="product-catalog-filter-panel" data-product-catalog-mobile-filters=""
                    class="peer sr-only lg:hidden" />
                <label for="product-catalog-mobile-filters"
                    class="flex w-fit cursor-pointer items-center gap-2 rounded-lg border border-input bg-background px-3 py-2 text-sm font-medium peer-checked:[&>svg]:rotate-180 peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-ring lg:hidden">
                    {filters_label.clone()}
                    <Icon name=IconName::ChevronDown size=16 class="shrink-0" />
                </label>
                <aside id="product-catalog-filter-panel" aria-label=filters_label
                    class="hidden min-w-0 space-y-4 rounded-lg border border-border bg-card p-4 peer-checked:block lg:block">
                    <form method="get" data-product-catalog-form=ajax_catalog.then_some("true")
                        class="grid items-start gap-4 sm:grid-cols-2 lg:grid-cols-1">
                        <div class="min-w-0 space-y-2">
                            <label for="product-catalog-search" class="text-sm font-medium text-foreground">
                                {search_label}
                            </label>
                            <input
                                id="product-catalog-search"
                                name="search"
                                type="search"
                                value=current_search
                                placeholder=search_placeholder
                                class="h-10 w-full rounded-lg border border-input bg-background px-3 text-sm text-foreground outline-none transition focus:border-ring focus:ring-2 focus:ring-ring/20"
                            />
                        </div>
                        <div class="min-w-0 space-y-2">
                            <label for="product-catalog-category" class="text-sm font-medium text-foreground">
                                {category_label}
                            </label>
                            <Suspense fallback=move || view! {
                                <select
                                    id="product-catalog-category"
                                    name="category_id"
                                    class="h-10 w-full rounded-lg border border-input bg-background px-3 text-sm text-foreground"
                                >
                                    <option value=category_fallback_value.clone()>{category_fallback_label.clone()}</option>
                                </select>
                            }>
                                {move || {
                                    let selected_category_id = category_options_selected.clone();
                                    let all_categories = category_options_all_label.clone();
                                    let load_error = category_load_error.clone();
                                    Suspend::new(async move {
                                        let options = match catalog_options_resource.await {
                                            Ok(options) => options,
                                            Err(error) => return view! {
                                                <input type="hidden" name="category_id" value=selected_category_id />
                                                <ProductTransportErrorMessage context=load_error error />
                                            }.into_any(),
                                        };
                                        view! {
                                            <select
                                                id="product-catalog-category"
                                                name="category_id"
                                                class="h-10 w-full rounded-lg border border-input bg-background px-3 text-sm text-foreground outline-none transition focus:border-ring focus:ring-2 focus:ring-ring/20"
                                            >
                                                <option value="" selected=selected_category_id.is_empty()>{all_categories}</option>
                                                {options.category_options.into_iter().map(|option| {
                                                    let selected = option.value == selected_category_id;
                                                    view! {
                                                        <option value=option.value selected=selected>{option.label}</option>
                                                    }
                                                }).collect_view()}
                                            </select>
                                        }.into_any()
                                    })
                                }}
                            </Suspense>
                        </div>
                        <div class="min-w-0 space-y-2">
                            <label for="product-catalog-attribute-filters" class="text-sm font-medium text-foreground">
                                {attribute_filters_label}
                            </label>
                            <input
                                id="product-catalog-attribute-filters"
                                name="attribute_filters"
                                type="text"
                                value=current_attribute_filters
                                placeholder=attribute_filters_placeholder
                                class="h-10 w-full rounded-lg border border-input bg-background px-3 text-sm text-foreground outline-none transition focus:border-ring focus:ring-2 focus:ring-ring/20"
                            />
                            <p class="text-xs text-muted-foreground">{attribute_filters_help}</p>
                        </div>
                        {sidebar_min_price.map(|value| view! { <input type="hidden" name="min_price" value=value /> })}
                        {sidebar_max_price.map(|value| view! { <input type="hidden" name="max_price" value=value /> })}
                        {list_view.then(|| view! { <input type="hidden" name="view" value="list" /> })}
                        {per_page_field.map(|size| view! { <input type="hidden" name="per_page" value=size /> })}
                        {brand_search.map(|value| view! { <input type="hidden" name="brand_search" value=value /> })}
                        {current_brand_id.map(|value| view! { <input type="hidden" name="brand_id" value=value /> })}
                        {current_tag_id.map(|value| view! { <input type="hidden" name="tag_id" value=value /> })}
                        <input type="hidden" name="sort_by" value=current_sort_by />
                        <input type="hidden" name="sort_direction" value=current_sort_direction />
                        {currency.map(|value| view! { <input type="hidden" name="currency" value=value /> })}
                        {region_id.map(|value| view! { <input type="hidden" name="region_id" value=value /> })}
                        {price_list_id.map(|value| view! { <input type="hidden" name="price_list_id" value=value /> })}
                        {channel_id.map(|value| view! { <input type="hidden" name="channel_id" value=value /> })}
                        {channel_slug.map(|value| view! { <input type="hidden" name="channel_slug" value=value /> })}
                        {quantity.map(|value| view! { <input type="hidden" name="quantity" value=value /> })}
                        <div class="flex flex-wrap items-center gap-3 self-end">
                            <button
                                type="submit"
                                class="inline-flex h-10 items-center justify-center rounded-lg bg-primary px-4 text-sm font-medium text-primary-foreground transition hover:bg-primary/90 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                            >
                                {submit_label}
                            </button>
                            {reset_href.map(|href| view! {
                                <a data-product-catalog-link="" class="text-xs text-muted-foreground underline underline-offset-2 hover:text-foreground" href=href>{reset_label}</a>
                            })}
                        </div>
                    </form>
                    <Suspense fallback=move || view! { <div class="h-24 animate-pulse rounded-lg bg-muted"></div> }>
                        {move || {
                            let facet_route_base = facet_route_base.clone();
                            let facet_controls = facet_controls.clone();
                            let facet_labels = facet_labels.clone();
                            let load_error = facets_load_error.clone();
                            Suspend::new(async move {
                                let facets = match catalog_facets_resource.await {
                                    Some(Ok(facets)) => facets,
                                    Some(Err(error)) => return view! { <ProductTransportErrorMessage context=load_error error /> }.into_any(),
                                    None => return ().into_any(),
                                };
                                let view_model = build_catalog_facet_filters_view_model(
                                    facet_route_base.as_str(),
                                    facets.as_slice(),
                                    &facet_controls,
                                    facet_labels,
                                );
                                view! { <CatalogFacetFilters view_model compact=catalog_only /> }.into_any()
                            })
                        }}
                    </Suspense>
                    <Suspense fallback=|| ()>
                        {move || Suspend::new(async move {
                            let directory = brand_directory.await.ok().flatten()?;
                            let (base, controls, search, locale) = brand_directory_context.get_value();
                            Some(view! { <CatalogBrandPanel directory base controls search locale page /> })
                        })}
                    </Suspense>
                    <Suspense fallback=|| ()>
                        {move || Suspend::new(async move {
                            let data = resource.await.ok()?;
                            let (base, controls, brand_search, locale) = price_panel_context.get_value();
                            let available = controls.probe_price_filter && data.products.price_filter_available == Some(true);
                            Some(view! { <CatalogPriceRange base controls available brand_search locale /> })
                        })}
                    </Suspense>
                </aside>
                <div id="product-results" role="region" aria-label=catalog_results tabindex="-1"
                    class="min-w-0 scroll-mt-24 rounded-sm focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ring aria-busy:opacity-60">
                    <Suspense fallback=|| view! { <div class="grid grid-cols-2 gap-3 sm:grid-cols-3"><div class="h-48 animate-pulse rounded-lg bg-muted"></div><div class="h-48 animate-pulse rounded-lg bg-muted"></div></div> }>
                        {move || {
                            let resource = resource;
                            let load_error = shell.load_error.clone();
                            Suspend::new(async move {
                                match resource.await {
                                    Ok(data) => view! {
                                        <CatalogRail catalog=data.products controls=results_controls.get_value()
                                            standalone=catalog_only catalog_options=catalog_options_resource catalog_facets=catalog_facets_resource />
                                    }.into_any(),
                                    Err(err) => if let Some((href, label, remove_brand)) = catalog_retry.get_value() {
                                        view! {
                                            <div class="space-y-2">
                                                <ProductTransportErrorMessage context=load_error error=err />
                                                <a href=href rel="external"
                                                    class=button_classes(ButtonVariant::Outline, Size::Sm, None)>
                                                    {label}
                                                </a>
                                                {price_failure_recovery.get_value().map(|(href, label)| view! {
                                                    <a data-product-catalog-link="" href=href
                                                        class=button_classes(ButtonVariant::Outline, Size::Sm, Some("ms-2"))>{label}</a>
                                                })}
                                                {remove_brand.map(|(href, label)| view! {
                                                    <a data-product-catalog-link="" href=href
                                                        class=button_classes(ButtonVariant::Outline, Size::Sm, Some("ms-2"))>
                                                        {label}
                                                    </a>
                                                })}
                                            </div>
                                        }.into_any()
                                    } else {
                                        view! { <ProductTransportErrorMessage context=load_error error=err /> }.into_any()
                                    },
                                }
                            })
                        }}
                    </Suspense>
                </div>
            </div>
        </section>
    }.into_any()
}

#[component]
fn CatalogPriceRange(
    base: String,
    controls: crate::catalog_controls::CatalogListInput,
    available: bool,
    #[prop(optional_no_strip)] brand_search: Option<String>,
    #[prop(optional_no_strip)] locale: Option<String>,
) -> impl IntoView {
    use rustok_ui_leptos::{Button, Input, Label};
    let locale = locale.as_deref();
    let active = controls.min_price.is_some() || controls.max_price.is_some();
    let list_view =
        use_context::<UiRouteContext>().is_some_and(|route| crate::core::catalog_list_view(&route));
    let scoped = apply_ui_query_pairs(
        &base,
        &[
            ("brand_search", brand_search.clone()),
            ("view", list_view.then(|| "list".to_owned())),
        ],
    );
    let clear_href = crate::core::clear_catalog_price_href(&scoped, &controls);
    let clear = t(locale, "product-list-price-clear", "Clear price range");
    let heading = t(locale, "product-list-price-range", "Price range");
    let section_label = heading.clone();
    let minimum = t(locale, "product-list-price-min", "Minimum price");
    let maximum = t(locale, "product-list-price-max", "Maximum price");
    let currency = t(locale, "product-list-price-currency", "Currency code");
    let apply = t(locale, "product-list-price-apply", "Apply price range");
    let invalid = t(
        locale,
        "product-list-price-invalid",
        "Enter a valid price range and currency.",
    );
    let fields = crate::core::catalog_brand_search_fields(&controls)
        .into_iter()
        .filter(|(key, _)| !matches!(*key, "min_price" | "max_price" | "currency"))
        .chain([("brand_search", brand_search)])
        .collect::<Vec<_>>();
    view! {
        {(available || active).then(|| view! {
            <section aria-label=section_label class="space-y-2 rounded-lg border border-border p-3">
                <h3 class="text-sm font-semibold">{heading}</h3>
                {available.then(|| view! {
                    <form method="get" action=base data-product-catalog-form=""
                        data-product-catalog-price-invalid=invalid class="grid min-w-0 gap-2">
                        {list_view.then(|| view! { <input type="hidden" name="view" value="list" /> })}
                        {fields.into_iter().filter_map(|(key, value)| value.map(|value| view! {
                            <input type="hidden" name=key value=value />
                        })).collect_view()}
                        <div class="min-w-0 space-y-1">
                            <Label r#for="catalog-min-price">{minimum}</Label>
                            <Input id="catalog-min-price" name="min_price" input_mode="decimal"
                                default_value=controls.min_price.unwrap_or_default() render_value=true attr:maxlength="17"
                                attr:pattern="[0-9]{1,10}([.,][0-9]{1,6})?" />
                        </div>
                        <div class="min-w-0 space-y-1">
                            <Label r#for="catalog-max-price">{maximum}</Label>
                            <Input id="catalog-max-price" name="max_price" input_mode="decimal"
                                default_value=controls.max_price.unwrap_or_default() render_value=true attr:maxlength="17"
                                attr:pattern="[0-9]{1,10}([.,][0-9]{1,6})?" />
                        </div>
                        <div class="min-w-0 space-y-1">
                            <Label r#for="catalog-price-currency">{currency}</Label>
                            <Input id="catalog-price-currency" name="currency" required=true
                                default_value=controls.currency_code.unwrap_or_default() render_value=true
                                attr:maxlength="3" attr:pattern="[A-Za-z]{3}" />
                        </div>
                        <Button r#type="submit" variant=ButtonVariant::Outline size=Size::Sm>{apply}</Button>
                    </form>
                })}
                {active.then(|| view! {
                    <a href=clear_href data-product-catalog-link=""
                        class=button_classes(ButtonVariant::Link, Size::Sm, None)>{clear}</a>
                })}
            </section>
        })}
    }
}

#[component]
fn CatalogBrandPanel(
    directory: crate::model::CatalogBrandDirectory,
    base: String,
    controls: crate::catalog_controls::CatalogListInput,
    page: u64,
    #[prop(optional_no_strip)] search: Option<String>,
    #[prop(optional_no_strip)] locale: Option<String>,
) -> impl IntoView {
    use rustok_ui_leptos::{Button, Input, Label};
    let locale = locale.as_deref();
    let heading = t(locale, "product-list-brand-filter", "Brand");
    let section_label = heading.clone();
    let search_label = t(locale, "product-list-brand-search", "Search brands");
    let submit_label = search_label.clone();
    let truncated = t(
        locale,
        "product-list-brand-truncated",
        "More brands are available. Search by name to narrow the list.",
    );
    let empty = t(
        locale,
        "product-list-brand-empty",
        "No brands match this search.",
    );
    if directory.entries.len() > 24 {
        return ().into_any();
    }
    let has_more = directory.has_more;
    let mut seen = std::collections::HashSet::new();
    let entries = directory
        .entries
        .into_iter()
        .filter(|entry| {
            !entry.id.is_nil() && !entry.name.trim().is_empty() && seen.insert(entry.id)
        })
        .collect::<Vec<_>>();
    let show_empty = entries.is_empty();
    let list_view =
        use_context::<UiRouteContext>().is_some_and(|route| crate::core::catalog_list_view(&route));
    let scoped = apply_ui_query_pairs(
        &base,
        &[
            ("brand_search", search.clone()),
            ("view", list_view.then(|| "list".to_owned())),
        ],
    );
    let fields = crate::core::catalog_brand_search_fields(&controls);
    let remove_brand = crate::core::clear_catalog_brand_href(&scoped, &controls);
    let remove_label = t(locale, "product-list-remove-brand", "Remove brand");
    view! {
        <section aria-label=section_label class="min-w-0 space-y-2 border-t border-border pt-3">
            <h3 class="text-sm font-semibold">{heading}</h3>
            <form method="get" action=base data-product-catalog-form="" class="space-y-2">
                {list_view.then(|| view! { <input type="hidden" name="view" value="list" /> })}
                {fields.into_iter().filter_map(|(field, value)| value.map(|value| view! {
                    <input type="hidden" name=field value=value />
                })).collect_view()}
                {(page > 1).then(|| view! { <input type="hidden" name="page" value=page.to_string() /> })}
                <Label r#for="product-catalog-brand-search">{search_label}</Label>
                <Input r#type="search" id="product-catalog-brand-search" name="brand_search"
                    default_value=search.unwrap_or_default() render_value=true attr:maxlength="128" />
                <Button r#type="submit" variant=ButtonVariant::Outline size=Size::Sm>{submit_label}</Button>
            </form>
            {show_empty.then(|| view! { <p class="text-sm text-muted-foreground">{empty}</p> })}
            <ul class="space-y-1">
                {entries.into_iter().map(|entry| {
                    let href = crate::core::select_catalog_brand_href(&scoped, &controls, entry.id);
                    view! {
                        <li>
                            <a data-product-catalog-link="" href=href
                                aria-current=(controls.brand_id == Some(entry.id)).then_some("true")
                                class=button_classes(ButtonVariant::Link, Size::Sm,
                                    Some("h-auto min-w-0 max-w-full whitespace-normal p-0 text-start underline [overflow-wrap:anywhere]"))>
                                <bdi dir="auto">{entry.name.trim().to_owned()}</bdi>
                            </a>
                        </li>
                    }
                }).collect_view()}
            </ul>
            {has_more.then(|| view! { <p class="text-xs text-muted-foreground">{truncated}</p> })}
            {remove_brand.map(|href| view! {
                <a data-product-catalog-link="" href=href
                    class=button_classes(ButtonVariant::Outline, Size::Sm, None)>{remove_label}</a>
            })}
        </section>
    }.into_any()
}

#[component]
fn CatalogCategoryHeader(
    navigation: CatalogCategoryNavigation,
    #[prop(optional_no_strip)] decoration: Option<AnyView>,
) -> impl IntoView {
    let (section_label, links) = if navigation.children.is_empty() {
        (navigation.sibling_label, navigation.siblings)
    } else {
        (navigation.child_label, navigation.children)
    };
    let aria_label = section_label.clone();
    let category_links = (!links.is_empty()).then(|| view! {
        <nav aria-label=aria_label class="space-y-2">
            <p class="text-sm font-medium text-foreground">{section_label}</p>
            <ul class="flex flex-wrap gap-2">
                {links.into_iter().map(|link| view! {
                    <li>
                        <a data-product-catalog-link="" href=link.href class=button_classes(ButtonVariant::Outline, Size::Sm, Some("h-auto whitespace-normal text-start"))>
                            {link.label}
                        </a>
                    </li>
                }).collect_view()}
            </ul>
        </nav>
    });
    view! {
        <div class="space-y-3">
            <ProductBreadcrumbs label=navigation.breadcrumb_label crumbs=navigation.breadcrumbs />
            <h2 class="text-3xl font-semibold text-card-foreground">{navigation.title}</h2>
            {category_links}
            {decoration.map(|layout| view! { <div data-product-catalog-decoration="">{layout}</div> })}
        </div>
    }
}

/// Storefront facet panel: every bucket toggles one `code=value` selection in the URL, so the
/// selection stays shareable. Native disclosure is presentation only; unbounded
/// domains keep the free-form filter input owned by the catalog controls.
#[component]
pub fn CatalogFacetFilters(
    view_model: CatalogFacetFiltersViewModel,
    #[prop(optional)] compact: bool,
) -> impl IntoView {
    if view_model.show_empty_state {
        return view! {
            <p class="mt-6 text-sm text-muted-foreground">{view_model.empty_message}</p>
        }
        .into_any();
    }

    let title = view_model.title;
    let clear_label = view_model.clear_label.clone();
    let clear_href = view_model.clear_href;
    let facets = view_model.facets;
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let more = t(
        route_context.locale.as_deref(),
        "product-list-facet-more",
        "Show more options",
    );
    let fewer = t(
        route_context.locale.as_deref(),
        "product-list-facet-fewer",
        "Show fewer options",
    );

    view! {
        <section class="border-t border-border pt-3">
            <div class="flex items-center justify-between gap-3">
                <h3 class="text-sm font-medium text-foreground">{title}</h3>
                {clear_href.map(|href| {
                    let clear_label = clear_label.clone();
                    view! {
                        <a
                            class="text-xs font-medium text-muted-foreground underline-offset-2 transition hover:text-foreground hover:underline"
                            data-product-catalog-link="" href=href
                        >
                            {clear_label}
                        </a>
                    }
                })}
            </div>
            <div class="mt-3 grid gap-4 sm:grid-cols-2 lg:grid-cols-1">
                {facets.into_iter().map(|facet| {
                    let facet_clear_label = facet.clear_label.clone();
                    let facet_clear_href = facet.clear_href.clone();
                    let unbounded_hint = facet.unbounded_hint.clone();
                    let truncated_hint = facet.truncated_hint.clone();
                    let facet_name = facet.label.clone();
                    let (visible, remaining) = crate::core::split_catalog_facet_values(facet.values, compact);
                    let more = more.clone();
                    let fewer = fewer.clone();
                    view! {
                        <div class="min-w-0 space-y-2" data-product-catalog-facet=compact.then_some(facet.code)>
                            <div class="flex items-center justify-between gap-2">
                                <p class="truncate text-xs font-medium uppercase tracking-[0.16em] text-muted-foreground">
                                    {facet.label}
                                </p>
                                {facet_clear_href.map(|href| view! {
                                    <a
                                        class="shrink-0 text-xs text-muted-foreground transition hover:text-foreground"
                                        data-product-catalog-link="" href=href
                                    >
                                        {facet_clear_label.clone()}
                                    </a>
                                })}
                            </div>
                            {unbounded_hint.map(|hint| view! {
                                <p class="text-xs text-muted-foreground">{hint}</p>
                            })}
                            <ul class="space-y-1">
                                {visible.into_iter().map(catalog_facet_bucket).collect_view()}
                            </ul>
                            {(!remaining.is_empty()).then(|| view! {
                                <details class="group space-y-1" data-product-catalog-facet-disclosure="">
                                    <summary class=button_classes(ButtonVariant::Ghost, Size::Sm, Some(
                                        "w-fit cursor-pointer list-none [&::-webkit-details-marker]:hidden"))>
                                        <span class="group-open:hidden">{more}</span>
                                        <span class="hidden group-open:inline">{fewer}</span>
                                        <span class="sr-only">{": "}{facet_name}</span>
                                        <Icon name=IconName::ChevronDown size=14 class="group-open:rotate-180" />
                                    </summary>
                                    <ul class="space-y-1">
                                        {remaining.into_iter().map(catalog_facet_bucket).collect_view()}
                                    </ul>
                                </details>
                            })}
                            {truncated_hint.map(|hint| view! {
                                <p class="text-xs text-muted-foreground">{hint}</p>
                            })}
                        </div>
                    }
                }).collect_view()}
            </div>
        </section>
    }
    .into_any()
}

fn catalog_facet_bucket(value: crate::core::CatalogFacetValueViewModel) -> impl IntoView {
    view! {
        <li>
            <a class="flex items-center justify-between gap-2 rounded-lg px-2 py-1 text-sm text-foreground transition hover:bg-muted"
                data-product-catalog-link="" data-product-catalog-facet-value=value.value
                href=value.href aria-pressed=value.selected.to_string()>
                <span class="flex min-w-0 items-center gap-2">
                    <span class="text-xs text-muted-foreground">{value.marker}</span>
                    <span class="truncate">{value.label}</span>
                </span>
                <span class="shrink-0 text-xs text-muted-foreground">{value.count_label}</span>
            </a>
        </li>
    }
}

#[component]
fn ProductTransportErrorMessage(
    context: String,
    error: transport::ProductTransportError,
) -> impl IntoView {
    let evidence = build_transport_error_dom_evidence(
        &context,
        error.failed_path.as_str(),
        error.fallback_attempted,
        error.native_error.as_deref(),
        error.graphql_error.as_deref(),
        error.to_string().as_str(),
    );

    view! {
        <div
            class="rounded-2xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive"
            role="alert"
            data-product-transport-failed-path=evidence.failed_path
            data-product-transport-fallback-attempted=evidence.fallback_attempted
            data-product-transport-native-error=evidence.native_error
            data-product-transport-graphql-error=evidence.graphql_error
        >
            {evidence.message}
        </div>
    }
}

#[component]
fn SelectedProductCard(
    product: Option<ProductDetail>,
    category: Option<UiBreadcrumb>,
    initial_quote: Option<crate::core::buyer::BuyerQuoteObservation>,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let Some(mut product) = product else {
        let view_model = build_selected_product_empty_view_model(locale.as_deref());
        return view! {
            <article class="rounded-3xl border border-dashed border-border p-8">
                <h3 class="text-lg font-semibold text-card-foreground">
                    {view_model.title}
                </h3>
                <p class="mt-2 text-sm text-muted-foreground">
                    {view_model.body}
                </p>
            </article>
        }
        .into_any();
    };

    let related_base = route_context.module_route_base(&resolve_route_segment(
        route_context.route_segment.as_deref(),
    ));
    let same_brand = std::mem::take(&mut product.same_brand);
    let has_same_brand = !same_brand.is_empty();
    let brand_base = related_base.clone();
    let primary_brand_href = product
        .primary_brand_id
        .filter(|id| !id.is_nil())
        .map(|id| crate::core::catalog_brand_href(&related_base, id));
    let tag_base = related_base.clone();
    let related_currency = crate::core::buyer::route_input(&route_context)
        .ok()
        .and_then(|input| input.currency_code);
    let recommendations = rustok_product_relations_storefront::ProductRecommendations {
        related: std::mem::take(&mut product.related_products),
        accessories: std::mem::take(&mut product.accessories),
    };
    let recommendation_seed = (!recommendations.related.is_empty()
        || !recommendations.accessories.is_empty())
    .then(|| serde_json::to_string(&recommendations).ok())
    .flatten();
    let has_recommendations =
        !recommendations.related.is_empty() || !recommendations.accessories.is_empty();
    let view_model = build_selected_product_view_model(&product, locale.as_deref());
    let breadcrumbs = crate::core::build_product_breadcrumbs(
        &route_context,
        category.clone(),
        view_model.title.clone(),
    );
    let purchase_category =
        category.and_then(|category| category.href.map(|href| (category.label, href)));
    let category_label = t(locale.as_deref(), "product.list.categoryLabel", "Category");
    let tags_label = t(locale.as_deref(), "product-selected-tags-label", "Tags");
    let breadcrumb_label = t(
        locale.as_deref(),
        "product.selected.breadcrumbLabel",
        "Breadcrumb",
    );
    #[cfg(feature = "ssr")]
    let tenant = use_context::<rustok_api::TenantContext>().map(|tenant| tenant.slug);
    #[cfg(not(feature = "ssr"))]
    let tenant = rustok_auth_ui::ui::leptos::storage::get_tenant();
    let buyer = tenant.and_then(|tenant| {
        crate::core::buyer::snapshot(product.clone(), route_context.clone(), tenant).ok()
    });
    let is_bundle = product
        .product_type
        .as_deref()
        .unwrap_or("")
        .eq_ignore_ascii_case("bundle")
        || product
            .tags
            .iter()
            .any(|t| t.eq_ignore_ascii_case("bundle"));

    let gallery_product_id = product.id.clone();
    let initial_input = crate::core::buyer::route_input(&route_context)
        .ok()
        .and_then(|input| crate::core::buyer::build_input(&product, &route_context, &input).ok());
    let initial_availability = initial_input
        .as_ref()
        .and_then(|input| crate::core::buyer::selected_availability(&product, input));
    let initial_sku = initial_input
        .as_ref()
        .and_then(|input| crate::core::buyer::selected_sku(&product, &input.values))
        .map(str::to_owned);
    let initial_photo = initial_input
        .as_ref()
        .map(|input| {
            crate::core::variant_gallery_index(
                &product,
                crate::core::buyer::selected_variant(&product, &input.values),
            )
        })
        .unwrap_or(0);
    let share_variant = initial_input
        .as_ref()
        .and_then(|input| crate::core::buyer::share_variant_id(&product, &input.values));
    let share_href = crate::core::buyer::public_product_share_href(
        &route_context.canonical_module_route_base(&resolve_route_segment(
            route_context.route_segment.as_deref(),
        )),
        &product.id,
        share_variant,
    );
    let bundle_label = crate::i18n::t(locale.as_deref(), "product.selected.bundle", "Bundle");
    let brand_label = t(locale.as_deref(), "product-selected-brand-label", "Brand");
    let has_primary_brand = view_model.primary_brand_name.is_some();
    let purchase_label = crate::i18n::t(
        locale.as_deref(),
        "product.selected.purchase",
        "Product options and purchase",
    );
    let description_label = crate::i18n::t(
        locale.as_deref(),
        "product.selected.description",
        "Product description",
    );

    let about_label = t(
        locale.as_deref(),
        "product.selected.sections",
        "On this product page",
    );
    let description_id = format!("product-description-{}", product.id);
    let specs_id = format!("product-specifications-{}", product.id);
    let has_description = view_model.description.is_some();
    let has_specs = !view_model.attributes.is_empty();
    let has_tabs = has_description && has_specs;

    view! {
        <article data-product-detail-id=product.id.clone() class="min-w-0 space-y-6 rounded-xl border border-border bg-background p-4 sm:p-6">
            <ProductBreadcrumbs label=breadcrumb_label crumbs=breadcrumbs />
            <div class=if has_same_brand {
                "grid min-w-0 items-start gap-5 xl:grid-cols-[minmax(0,1fr)_14rem] xl:gap-6"
            } else {
                "min-w-0"
            }>
                <div class="grid min-w-0 gap-5 lg:grid-cols-2 lg:grid-rows-[auto_1fr] lg:gap-x-8 lg:gap-y-3">
                    <header class="min-w-0 space-y-2 lg:col-start-2 lg:row-start-1">
                        <h3 class="break-words text-2xl font-medium text-foreground">{view_model.title}</h3>
                        {(has_primary_brand || view_model.vendor.is_some() || is_bundle || share_href.is_some()).then(|| view! {
                            <div class="flex flex-wrap items-center gap-2 text-sm text-muted-foreground">
                                {view_model.primary_brand_name.map(|name| view! {
                                    <span class="min-w-0 [overflow-wrap:anywhere]">
                                        {brand_label}": "{match primary_brand_href {
                                        Some(href) => view! {
                                            <a href=href class=button_classes(ButtonVariant::Link, Size::Md,
                                                Some("h-auto min-w-0 max-w-full whitespace-normal p-0 text-start underline [overflow-wrap:anywhere]"))>
                                                <bdi dir="auto">{name}</bdi>
                                            </a>
                                        }.into_any(),
                                        None => view! { <bdi dir="auto" class="font-medium text-foreground">{name}</bdi> }.into_any(),
                                    }}
                                    </span>
                                })}
                                {view_model.vendor.map(|vendor| view! {
                                    <bdi dir="auto" class=if has_primary_brand {
                                        "min-w-0 break-words border-s border-border ps-2"
                                    } else { "min-w-0 break-words" }>{vendor}</bdi>
                                })}
                                {is_bundle.then(|| view! {
                                    <span class="rounded bg-secondary px-2 py-1 text-xs font-medium text-secondary-foreground">
                                        {bundle_label}
                                    </span>
                                })}
                                {share_href.map(|href| view! { <ProductShare href locale=locale.clone() /> })}
                            </div>
                        })}
                    </header>
                    <div class="min-w-0 lg:col-start-1 lg:row-span-2 lg:row-start-1">
                        <ProductGallery images=view_model.gallery product_id=gallery_product_id selected=initial_photo locale=locale.clone() />
                    </div>
                    <div class="min-w-0 space-y-3 self-start border-t border-border pt-4 lg:col-start-2 lg:row-start-2">
                        <h4 class="sr-only">{purchase_label}</h4>
                        {match buyer {
                            Some(snapshot) => view! { <super::buyer::ProductBuyerIsland snapshot initial_quote /> }.into_any(),
                            None => {
                                let loc = locale.as_deref();
                                let msg = crate::core::buyer::error_message(crate::core::buyer::BuyerError::Projection, loc);
                                let labels = crate::core::buyer::labels(loc);
                                let href = crate::core::buyer::reset_href(&route_context);
                                view! {
                                    <super::buyer::ProductAvailability
                                        availability=Signal::derive(move || initial_availability)
                                        locale=locale.clone()
                                    />
                                    <rustok_ui_leptos::Alert>{msg}</rustok_ui_leptos::Alert>
                                    <super::buyer::ProductSku
                                        sku=Signal::derive(move || initial_sku.clone())
                                        locale=locale.clone()
                                    />
                                    <a class="text-sm underline" href=href>{labels.reset}</a>
                                }.into_any()
                            }
                        }}
                        {purchase_category.map(|(name, href)| view! {
                            <p class="flex min-w-0 flex-wrap items-baseline gap-x-1 text-sm text-muted-foreground">
                                <span>{category_label}":"</span>
                                <a href=href class=button_classes(
                                    ButtonVariant::Link, Size::Md,
                                    Some("h-auto min-w-0 max-w-full whitespace-normal p-0 text-start underline [overflow-wrap:anywhere]"),
                                )>
                                    <bdi dir="auto">{name}</bdi>
                                </a>
                            </p>
                        })}
                        {(!view_model.tags.is_empty()).then(|| view! {
                            <p class="min-w-0 text-sm text-muted-foreground [overflow-wrap:anywhere]">
                                {tags_label}": "
                                {view_model.tags.into_iter().enumerate().map(|(index, tag)| view! {
                                    {(index > 0).then_some(", ")}
                                    {match tag.tag_id {
                                        Some(id) => view! {
                                            <a href=crate::core::catalog_tag_href(&tag_base, id)
                                                class=button_classes(ButtonVariant::Link, Size::Md,
                                                    Some("h-auto min-w-0 max-w-full whitespace-normal p-0 text-start underline [overflow-wrap:anywhere]"))>
                                                <bdi dir="auto">{tag.name}</bdi>
                                            </a>
                                        }.into_any(),
                                        None => view! { <bdi dir="auto" class="text-foreground">{tag.name}</bdi> }.into_any(),
                                    }}
                                }).collect_view()}
                            </p>
                        })}
                    </div>
                </div>
                {has_same_brand.then(|| view! {
                    <SameBrandRail cards=same_brand route_base=brand_base locale=locale.clone() />
                })}
            </div>

            {(has_description || has_specs).then(|| view! {
                <div
                    data-product-detail-tabs=has_tabs.then_some("true")
                    class="space-y-6 rounded-xl border border-border bg-card p-4 sm:p-6"
                >
                    {has_tabs.then(|| view! {
                        <ProductInformationTabs
                            label=about_label
                            description_id=description_id.clone()
                            description_label=description_label.clone()
                            specs_id=specs_id.clone()
                            specs_label=view_model.attributes_label.clone()
                        />
                    })}
                    {view_model.description.map(|description| view! {
                        <section id=description_id data-product-detail-tab-panel=has_tabs.then_some("true") class="scroll-mt-24 space-y-3">
                            <h4 class="text-lg font-semibold text-foreground">{description_label}</h4>
                            <p class="whitespace-pre-line break-words text-sm leading-7 text-muted-foreground">{description}</p>
                        </section>
                    })}
                    {has_specs.then(|| view! {
                        <section id=specs_id data-product-detail-tab-panel=has_tabs.then_some("true") class="scroll-mt-24 space-y-3">
                            <h4 class="text-lg font-semibold text-foreground">{view_model.attributes_label}</h4>
                            <dl class="divide-y divide-border rounded-lg border border-border">
                                {view_model.attributes.into_iter().map(|attribute| view! {
                                    <div class="grid min-w-0 gap-1 px-4 py-3 text-sm sm:grid-cols-[minmax(0,1fr)_minmax(0,2fr)] sm:gap-4">
                                        <dt class="break-words font-medium text-foreground">{attribute.label}</dt>
                                        <dd class="break-words text-muted-foreground">{attribute.values.join(" · ")}</dd>
                                    </div>
                                }).collect_view()}
                            </dl>
                        </section>
                    })}
                </div>
            })}
            {has_recommendations.then(|| view! {
                <div data-product-recommendations-seed=recommendation_seed class="space-y-6">
                    {super::recommendations::rails(related_base, locale.clone(), related_currency, recommendations)}
                </div>
            })}
        </article>
    }.into_any()
}

#[component]
fn ProductInformationTabs(
    label: String,
    description_id: String,
    description_label: String,
    specs_id: String,
    specs_label: String,
) -> impl IntoView {
    use rustok_ui::{Orientation, tabs_list_classes, tabs_trigger_classes};

    let list_class = tabs_list_classes(
        Orientation::Horizontal,
        Some("h-auto! max-w-full flex-wrap justify-start! gap-1"),
    );
    let tab_class = tabs_trigger_classes(
        false,
        false,
        Some(
            "min-w-0 max-w-full whitespace-normal! aria-selected:bg-background aria-selected:font-semibold aria-selected:text-foreground aria-selected:shadow-xs",
        ),
    );
    view! {
        <nav aria-label=label data-product-detail-tab-list="true" class=list_class>
            <a
                id=format!("{description_id}-tab")
                href=format!("#{description_id}")
                data-product-detail-tab=description_id
                class=tab_class.clone()
            >{description_label}</a>
            <a id=format!("{specs_id}-tab") href=format!("#{specs_id}") data-product-detail-tab=specs_id class=tab_class>
                {specs_label}
            </a>
        </nav>
    }
}

#[component]
fn ProductBreadcrumbs(label: String, crumbs: Vec<UiBreadcrumb>) -> impl IntoView {
    use rustok_ui_leptos::{Icon, IconName};

    view! {
        <nav aria-label=label>
            <ol class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-sm text-muted-foreground">
                {crumbs.into_iter().enumerate().map(|(index, crumb)| view! {
                    <li class="flex min-w-0 max-w-full items-center gap-2">
                        {(index > 0).then(|| view! {
                            <Icon name=IconName::ChevronRight size=14 class="shrink-0 rtl:rotate-180" />
                        })}
                        {match crumb.href {
                            Some(href) => view! {
                                <a data-product-catalog-link="" href=href class="min-w-0 break-words rounded underline-offset-2 hover:text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">
                                    {crumb.label}
                                </a>
                            }.into_any(),
                            None => view! {
                                <span aria-current=crumb.is_current.then_some("page") class="min-w-0 break-words font-medium text-foreground">
                                    {crumb.label}
                                </span>
                            }.into_any(),
                        }}
                    </li>
                }).collect_view()}
            </ol>
        </nav>
    }
}

#[component]
fn SameBrandRail(
    cards: Vec<crate::model::SameBrandCard>,
    route_base: String,
    locale: Option<String>,
) -> impl IntoView {
    let title = t(
        locale.as_deref(),
        "product.selected.sameBrand",
        "Same Brand",
    );
    let aria_label = title.clone();
    view! {
        <aside aria-label=aria_label class="min-w-0 space-y-3 rounded-lg border border-border bg-card p-3 sm:p-4">
            <h4 class="text-base font-semibold text-foreground">{title}</h4>
            <ul role="list" class="grid list-none gap-2 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-1">
                {cards.into_iter().map(|card| {
                    let href = apply_ui_query_pairs(&route_base, &[("product_id", Some(card.id.to_string()))]);
                    view! {
                        <li class="min-w-0">
                            <Card class="h-full gap-0! overflow-hidden py-0!">
                                <a href=href class="group flex h-full items-center gap-2 rounded-xl p-2 focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring">
                                    <div class="flex size-12 shrink-0 items-center justify-center overflow-hidden rounded bg-muted/30">
                                        {if let Some(image) = card.primary_image.filter(|image| !image.url.trim().is_empty()) {
                                            view! { <img src=image.url alt=image.alt_text.unwrap_or_default() loading="lazy" class="h-full w-full object-contain" /> }.into_any()
                                        } else {
                                            view! { <rustok_ui_leptos::Icon name=rustok_ui_leptos::IconName::Package size=24 class="text-muted-foreground" /> }.into_any()
                                        }}
                                    </div>
                                    <span class="min-w-0 line-clamp-2 text-sm font-semibold text-foreground [overflow-wrap:anywhere] group-hover:underline group-focus-visible:underline">
                                        {card.title}
                                    </span>
                                </a>
                            </Card>
                        </li>
                    }
                }).collect_view()}
            </ul>
        </aside>
    }
}

#[component]
fn ProductShare(href: String, locale: Option<String>) -> impl IntoView {
    use rustok_ui_leptos::{Button, Icon, IconName, Input};

    let locale = locale.as_deref();
    let open = t(locale, "product.selected.shareOpen", "Open product link");
    let copy = t(locale, "product.selected.shareCopy", "Copy product link");
    let copied = t(
        locale,
        "product.selected.shareCopied",
        "Product link copied.",
    );
    let manual = t(
        locale,
        "product.selected.shareManual",
        "Couldn’t copy automatically. Copy the link below.",
    );
    let field = t(locale, "product.selected.shareField", "Product link");
    let share_href = href.clone();

    view! {
        <div
            data-product-share="true"
            data-product-share-href=share_href
            data-product-share-generation="0"
            data-product-share-copied=copied
            data-product-share-manual-message=manual
            class="min-w-0"
        >
            <span data-product-share-direct-shell="true">
                <a
                    data-product-share-direct="true"
                    href=href
                    class=button_classes(ButtonVariant::Outline, Size::Sm, None)
                >{open}</a>
            </span>
            <span hidden data-product-share-copy-shell="true">
                <Button variant=ButtonVariant::Outline size=Size::Sm attr:data-product-share-copy="true">
                    <Icon name=IconName::Copy />
                    {copy}
                </Button>
            </span>
            <p data-product-share-status="true" role="status" aria-atomic="true" class="text-sm text-muted-foreground"></p>
            <div hidden data-product-share-fallback="true">
                <Input
                    aria_label=field
                    size=Size::Sm
                    class="mt-1 max-w-full font-mono"
                    attr:readonly=true
                    attr:data-product-share-input="true"
                />
            </div>
        </div>
    }
}

#[component]
fn ProductGallery(
    images: Vec<crate::core::SelectedProductImageViewModel>,
    product_id: String,
    selected: usize,
    locale: Option<String>,
) -> impl IntoView {
    const FRAME: &str =
        "aspect-square min-w-0 items-center justify-center overflow-hidden rounded-lg";
    let locale = locale.as_deref();
    let enlarge_label = t(
        locale,
        "product.selected.galleryEnlarge",
        "Open full-size photo (new tab)",
    );
    if images.is_empty() {
        let empty = crate::i18n::t(locale, "product.selected.galleryEmpty", "No product photo");
        return view! {
            <div class=format!("flex flex-col gap-3 border border-border bg-muted/30 p-4 text-sm text-muted-foreground {FRAME}")>
                <rustok_ui_leptos::Icon name=rustok_ui_leptos::IconName::Package class="size-12" />
                <span>{empty}</span>
            </div>
        }.into_any();
    }
    let can_enlarge = images.iter().any(|image| image.enlarge_href.is_some());
    let dialog_id = format!("product-photo-dialog-{product_id}");
    let open_label = t(locale, "product.selected.galleryOpen", "Enlarge photo");
    let count = images.len();
    let dialog_locale = locale.map(str::to_owned);
    if let [image] = images.as_slice() {
        let position = gallery_position(locale, 1, count);
        return view! {
            <div data-product-gallery=can_enlarge.then_some("true") data-product-gallery-label=open_label>
                <ProductGalleryImage image=image.clone() frame=format!("flex bg-card {FRAME}") eager=true enlarge_label position counter=format!("1 / {count}") />
                {can_enlarge.then(|| view! {
                    <ProductGalleryDialog id=dialog_id locale=dialog_locale multiple=false />
                })}
            </div>
        }.into_any();
    }

    let title = crate::i18n::t(locale, "product.selected.galleryTitle", "Product photos");
    let image_label = crate::i18n::t(locale, "product.selected.galleryImage", "Image");
    use rustok_ui_leptos::{Button, Icon, IconName};
    let previous = t(locale, "product.selected.galleryPrevious", "Previous photo");
    let next = t(locale, "product.selected.galleryNext", "Next photo");
    const INLINE_ARROW: &str = "pointer-events-auto size-10 shrink-0 rounded-full bg-card/95";
    let group = format!("product-gallery-{product_id}");
    // The rail stays static: its overflow clips the thumbnails, not the
    // absolute photo whose containing block is the outer fieldset. The grid
    // spacer reserves that photo's square, even when the desktop rail is long.
    // Each radio remains the photo's immediate sibling for native peer CSS and
    // the existing SKU/lightbox bridge. Place it in-flow with its label so
    // native keyboard selection can scroll the correct thumbnail into view.
    view! {
        <div data-product-gallery="true" data-product-gallery-label=open_label>
        <fieldset class="relative grid min-w-0 grid-cols-1 gap-2 md:grid-cols-[5rem_minmax(0,1fr)]">
            <legend class="sr-only">{title}</legend>
            <div aria-hidden="true" class="pointer-events-none col-start-1 row-start-1 aspect-square w-full md:col-start-2"></div>
            <div data-product-gallery-rail="true" class="col-start-1 row-start-2 flex min-h-0 min-w-0 gap-2 overflow-x-auto overflow-y-hidden p-1 md:row-start-1 md:flex-col md:overflow-x-hidden md:overflow-y-auto md:[contain:size]">
                {images.into_iter().enumerate().map(|(index, image)| {
                    let id = crate::core::gallery_radio_id(&product_id, index);
                    let label = format!("{image_label} {}: {}", index + 1, image.alt_text);
                    let thumb_url = image.url.clone();
                    let featured = selected == index;
                    let enlarge_label = enlarge_label.clone();
                    let position = gallery_position(locale, index + 1, count);
                    view! {
                        <div class="grid shrink-0">
                            <input id=id.clone() name=group.clone() type="radio" data-product-gallery-radio="true"
                                class="peer col-start-1 row-start-1 size-px self-center justify-self-center opacity-0" checked=featured />
                            <ProductGalleryImage image
                                frame=format!("absolute inset-x-0 top-0 hidden peer-checked:flex bg-card md:start-22 {FRAME}")
                                eager=featured enlarge_label position counter=format!("{} / {count}", index + 1) />
                            <label for=id class="col-start-1 row-start-1 flex size-16 cursor-pointer items-center justify-center overflow-hidden rounded-md border border-border bg-card p-1 hover:border-primary peer-checked:border-primary peer-focus-visible:ring-2 peer-focus-visible:ring-ring md:size-14">
                                <span class="sr-only">{label}</span>
                                <img src=thumb_url alt="" loading="lazy" class="h-full w-full object-contain" />
                            </label>
                        </div>
                    }
                }).collect_view()}
            </div>
            <div data-product-gallery-inline-controls="true" hidden
                class="pointer-events-none absolute inset-x-0 top-0 z-10 aspect-square md:start-22">
                <p data-product-gallery-inline-position="true" role="status" aria-live="polite" aria-atomic="true" class="sr-only"></p>
                <div class="absolute inset-x-0 top-1/2 flex -translate-y-1/2 items-center justify-between px-2 sm:px-3">
                    <Button variant=ButtonVariant::Outline size=Size::Icon class=INLINE_ARROW
                        aria_label=previous attr:data-product-gallery-inline-prev="true">
                        <Icon name=IconName::ChevronLeft size=20 class="rtl:rotate-180" />
                    </Button>
                    <Button variant=ButtonVariant::Outline size=Size::Icon class=INLINE_ARROW
                        aria_label=next attr:data-product-gallery-inline-next="true">
                        <Icon name=IconName::ChevronRight size=20 class="rtl:rotate-180" />
                    </Button>
                </div>
            </div>
        </fieldset>
        {can_enlarge.then(|| view! {
            <ProductGalleryDialog id=dialog_id locale=dialog_locale multiple=true />
        })}
        </div>
    }.into_any()
}

#[component]
fn ProductGalleryImage(
    image: crate::core::SelectedProductImageViewModel,
    frame: String,
    eager: bool,
    enlarge_label: String,
    position: String,
    counter: String,
) -> impl IntoView {
    let accessible_enlarge = if image.alt_text.trim().is_empty() {
        enlarge_label.clone()
    } else {
        format!("{enlarge_label}: {}", image.alt_text)
    };
    let (loading, fetch_priority) = if eager {
        ("eager", "high")
    } else {
        ("lazy", "auto")
    };
    let photo = view! {
        <img
            src=image.url
            alt=image.alt_text
            loading=loading
            fetchpriority=fetch_priority
            class="h-full w-full object-contain"
        />
    };
    view! {
        <figure data-product-gallery-frame="true" data-product-gallery-position=position
            data-product-gallery-counter=counter class=frame>
            {match image.enlarge_href {
                Some(href) => view! {
                    <a
                        data-product-gallery-open="true"
                        href=href
                        target="_blank"
                        rel="noopener noreferrer"
                        aria-label=accessible_enlarge
                        title=enlarge_label
                        class="flex h-full w-full min-w-0 cursor-zoom-in items-center justify-center rounded-md focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring"
                    >
                        {photo}
                    </a>
                }.into_any(),
                None => photo.into_any(),
            }}
        </figure>
    }
}

fn gallery_position(locale: Option<&str>, index: usize, total: usize) -> String {
    let mut args = rustok_ui_i18n::FluentArgs::new();
    args.set("index", index.to_string());
    args.set("total", total.to_string());
    crate::i18n::format(
        locale,
        "product-selected-galleryPosition",
        Some(&args),
        &format!("Photo {index} of {total}"),
    )
}

#[component]
fn ProductGalleryDialog(id: String, locale: Option<String>, multiple: bool) -> impl IntoView {
    use rustok_ui_leptos::{Button, Icon, IconName};

    let locale = locale.as_deref();
    let title = t(locale, "product.selected.galleryTitle", "Product photos");
    let title_id = format!("{id}-title");
    let labelled_by = title_id.clone();
    let viewport_id = format!("{id}-viewport");
    let zoom_controls = viewport_id.clone();
    let close = t(
        locale,
        "product.selected.galleryClose",
        "Close photo viewer",
    );
    let previous = t(locale, "product.selected.galleryPrevious", "Previous photo");
    let next = t(locale, "product.selected.galleryNext", "Next photo");
    let original = t(
        locale,
        "product.selected.galleryOriginal",
        "Open original in new tab",
    );
    let zoom = t(locale, "product-selected-galleryZoom", "2× zoom");
    let pan = t(
        locale,
        "product-selected-galleryPan",
        "Zoomed photo. Use the arrow keys to pan.",
    );
    let swipe_class = if multiple {
        "data-[zoomed=false]:[touch-action:pan-y_pinch-zoom]"
    } else {
        ""
    };
    const TOOL: &str = "text-white hover:bg-white/15! hover:text-white! focus-visible:ring-white!";
    const NAV: &str = "pointer-events-auto rounded-full bg-black/45 text-white hover:bg-black/70! hover:text-white! focus-visible:ring-white!";
    view! {
        <dialog
            id=id
            data-product-gallery-lightbox="true"
            aria-labelledby=labelled_by
            class="fixed inset-0 m-0 h-dvh max-h-none w-dvw max-w-none overflow-hidden overscroll-none border-0 bg-black p-0 text-white backdrop:bg-black [&:not([open])]:hidden"
        >
            <div class="flex h-full min-h-0 flex-col">
                <header class="flex min-w-0 shrink-0 items-center justify-between gap-2 px-3 py-2 sm:px-5">
                    <h2 id=title_id class="sr-only">{title}</h2>
                    <span data-lightbox-counter="true" dir="ltr" aria-hidden="true" class="text-sm tabular-nums text-white/80"></span>
                    <p data-lightbox-position="true" role="status" aria-live="polite" aria-atomic="true" class="sr-only"></p>
                    <div class="flex shrink-0 items-center gap-1">
                        <Button variant=ButtonVariant::Ghost size=Size::Icon aria_label=zoom.clone()
                            class=format!("{TOOL} aria-pressed:bg-white/20")
                            attr:title=zoom attr:data-lightbox-zoom="true" attr:aria-pressed="false" attr:aria-controls=zoom_controls>
                            <Icon name=IconName::Search size=20 />
                        </Button>
                        <span hidden>
                            <a data-lightbox-original="true" target="_blank" rel="noopener noreferrer"
                                aria-label=original.clone() title=original
                                class=button_classes(ButtonVariant::Ghost, Size::Icon, Some(TOOL))>
                                <Icon name=IconName::Eye size=20 />
                            </a>
                        </span>
                        <Button variant=ButtonVariant::Ghost size=Size::Icon aria_label=close.clone()
                            class=TOOL attr:title=close attr:data-lightbox-close="true">
                            <Icon name=IconName::X size=20 />
                        </Button>
                    </div>
                </header>
                <div class="relative min-h-0 flex-1">
                    <div
                        id=viewport_id
                        data-lightbox-viewport="true"
                        attr:data-zoomed="false"
                        tabindex="-1"
                        class=format!("group relative h-full w-full overflow-hidden overscroll-none data-[zoomed=true]:overflow-auto focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-white {swipe_class}")
                    >
                        <img data-lightbox-image="true" data-lightbox-pan-label=pan alt=""
                            class="block h-full w-full max-w-none object-contain group-data-[zoomed=true]:h-[200%] group-data-[zoomed=true]:w-[200%]" />
                    </div>
                    {multiple.then(|| view! {
                        <div class="pointer-events-none absolute inset-x-0 top-1/2 flex -translate-y-1/2 items-center justify-between px-2 sm:px-4">
                            <Button variant=ButtonVariant::Ghost size=Size::Icon class=NAV
                                aria_label=previous attr:data-lightbox-prev="true">
                                <Icon name=IconName::ChevronLeft size=20 class="rtl:rotate-180" />
                            </Button>
                            <Button variant=ButtonVariant::Ghost size=Size::Icon class=NAV
                                aria_label=next attr:data-lightbox-next="true">
                                <Icon name=IconName::ChevronRight size=20 class="rtl:rotate-180" />
                            </Button>
                        </div>
                    })}
                </div>
            </div>
        </dialog>
    }
}

#[component]
fn CatalogSortMenu(route_context: UiRouteContext, catalog_base: String) -> impl IntoView {
    let locale = route_context.locale.as_deref();
    let by = normalize_sort_by(read_route_query_value(&route_context, "sort_by"));
    let direction =
        normalize_sort_direction(read_route_query_value(&route_context, "sort_direction"));
    let active = (
        by.as_deref().unwrap_or("published_at"),
        direction.as_deref().unwrap_or("desc"),
    );
    let page_one = catalog_page_href(&route_context, &catalog_base, 1);
    let options = [
        (
            "published_at",
            "desc",
            "product-list-sortPublishedNewest",
            "Publication date: newest first",
        ),
        (
            "published_at",
            "asc",
            "product-list-sortPublishedOldest",
            "Publication date: oldest first",
        ),
        (
            "created_at",
            "desc",
            "product-list-sortCreatedNewest",
            "Creation date: newest first",
        ),
        (
            "created_at",
            "asc",
            "product-list-sortCreatedOldest",
            "Creation date: oldest first",
        ),
    ]
    .map(|(by, direction, key, fallback)| (by, direction, t(locale, key, fallback)));
    let sort_label = t(locale, "product-list-sortByLabel", "Sort by");
    let active_index = options
        .iter()
        .position(|(by, direction, _)| (*by, *direction) == active)
        .unwrap_or(0);
    let active_label = options[active_index].2.clone();

    view! {
        <details class="ms-auto min-w-0 text-sm">
            <summary class="cursor-pointer rounded px-2 py-1 font-medium hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring">
                {sort_label}": "{active_label}
            </summary>
            <ul class="mt-1 space-y-1 rounded-lg border border-border bg-background p-1">
                {options.into_iter().enumerate().map(|(index, (by, direction, label))| {
                    let choice = if index == active_index {
                        view! { <span aria-current="true" class="block rounded bg-accent px-2 py-1 font-medium">{label}</span> }.into_any()
                    } else {
                        let href = apply_ui_query_pairs(
                            &page_one,
                            &[("sort_by", Some(by.to_owned())), ("sort_direction", Some(direction.to_owned()))],
                        );
                        view! {
                            <a data-product-catalog-link="" href=href class="block rounded px-2 py-1 hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring">{label}</a>
                        }.into_any()
                    };
                    view! { <li>{choice}</li> }
                }).collect_view()}
            </ul>
        </details>
    }
}

#[component]
fn CatalogRail(
    catalog: ProductList,
    controls: crate::catalog_controls::CatalogListInput,
    standalone: bool,
    catalog_options: Resource<
        transport::TransportResult<crate::model::ProductCatalogSearchOptions>,
    >,
    catalog_facets: Resource<
        Option<transport::TransportResult<Vec<crate::model::ProductCatalogFacet>>>,
    >,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let route_segment = resolve_route_segment(route_context.route_segment.as_deref());
    let module_route_base = route_context.module_route_base(route_segment.as_str());
    let list_view = crate::core::catalog_list_view(&route_context);
    let grid_href = crate::core::catalog_view_href(&route_context, &module_route_base, false);
    let list_href = crate::core::catalog_view_href(&route_context, &module_route_base, true);
    let grid_label = t(locale.as_deref(), "product-list-view-grid", "Grid");
    let list_label = t(locale.as_deref(), "product-list-view-list", "List");
    let layout_label = t(
        locale.as_deref(),
        "product-list-view-layout",
        "Catalog layout",
    );
    let discovery_base = apply_ui_query_pairs(
        &module_route_base,
        &[
            ("view", list_view.then(|| "list".to_owned())),
            (
                "brand_search",
                crate::core::catalog_brand_search(route_context.query_value("brand_search")),
            ),
        ],
    );
    let view_model = build_catalog_rail_view_model(
        module_route_base.as_str(),
        &catalog.items,
        catalog.total,
        locale.as_deref(),
        build_product_catalog_rail_labels(locale.as_deref()),
    );

    let (previous, next) =
        catalog_page_targets(catalog.page, catalog.has_next, catalog.items.is_empty());
    let navigation_fields = crate::core::catalog_navigation_fields(&route_context, &controls);
    let page_href = |target| {
        let mut fields = navigation_fields.clone();
        fields.push(crate::core::catalog_navigation_page(target));
        apply_ui_query_pairs(&format!("{module_route_base}#product-results"), &fields)
    };
    let previous = previous.map(page_href);
    let next = next.map(page_href);
    let pagination = catalog_pagination_labels(locale.as_deref());
    let reset_filters =
        crate::core::catalog_zero_match_reset_href(&discovery_base, &controls, catalog.total);
    let applied_search = crate::core::applied_catalog_search(&discovery_base, &controls).map(|applied| {
        let label = t(locale.as_deref(), "product-list-applied-search", "Search");
        let clear = t(locale.as_deref(), "product-list-clear-search", "Clear search");
        view! {
            <div class="flex min-w-0 flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-card px-4 py-3">
                <p class="min-w-0 max-w-full text-sm text-foreground [overflow-wrap:anywhere]">
                    <span class="font-medium">{label}": "</span>
                    <bdi dir="auto" class="break-words">{applied.query}</bdi>
                </p>
                <a data-product-catalog-link="" href=applied.clear_href class=button_classes(ButtonVariant::Outline, Size::Sm, Some("h-auto whitespace-normal text-start"))>
                    {clear}
                </a>
            </div>
        }
    });

    let tag_filter = crate::core::clear_catalog_tag_href(&discovery_base, &controls).map(|href| {
        let label = t(locale.as_deref(), "product-list-tag-filter", "Tag");
        let remove = t(locale.as_deref(), "product-list-remove-tag", "Remove tag");
        view! {
            <a data-product-catalog-link="" href=href aria-label=remove
                class=button_classes(ButtonVariant::Outline, Size::Sm,
                    Some("h-auto max-w-full whitespace-normal text-start"))>
                {label}
                <Icon name=IconName::X size=14 class="shrink-0" />
            </a>
        }
    });
    let brand_filter =
        crate::core::clear_catalog_brand_href(&discovery_base, &controls).map(|href| {
            let label = t(locale.as_deref(), "product-list-brand-filter", "Brand");
            let remove = t(
                locale.as_deref(),
                "product-list-remove-brand",
                "Remove brand",
            );
            view! {
                <a data-product-catalog-link="" href=href aria-label=remove
                    class=button_classes(ButtonVariant::Outline, Size::Sm,
                        Some("h-auto max-w-full whitespace-normal text-start"))>
                    {label}
                    <Icon name=IconName::X size=14 class="shrink-0" />
                </a>
            }
        });
    let price_filter = standalone.then(|| {
        let currency = controls.currency_code.as_deref()?;
        let min = controls.min_price.as_deref();
        let max = controls.max_price.as_deref();
        let (key, fallback) = match (min, max) {
            (Some(min), Some(max)) => ("product-list-applied-price-between", format!("Price: {min}–{max} {currency}")),
            (Some(min), None) => ("product-list-applied-price-min", format!("Price: from {min} {currency}")),
            (None, Some(max)) => ("product-list-applied-price-max", format!("Price: up to {max} {currency}")),
            (None, None) => return None,
        };
        let label = crate::i18n::format(locale.as_deref(), key, Some(&rustok_ui_i18n::fluent_args!(
            "min" => min.unwrap_or_default().to_owned(),
            "max" => max.unwrap_or_default().to_owned(),
            "currency" => currency.to_owned(),
        )), &fallback);
        let clear = crate::i18n::format(locale.as_deref(), "product-list-remove-applied-price",
            Some(&rustok_ui_i18n::fluent_args!("range" => label.clone())),
            &format!("Clear price range: {label}"));
        let href = crate::core::clear_catalog_price_href(&discovery_base, &controls);
        Some(view! {
            <a data-product-catalog-link="" href=href aria-label=clear
                class=button_classes(ButtonVariant::Outline, Size::Sm,
                    Some("h-auto max-w-full whitespace-normal text-start"))>
                <bdi class="min-w-0 [overflow-wrap:anywhere]">{label}</bdi>
                <span aria-hidden="true"><Icon name=IconName::X size=14 class="shrink-0" /></span>
            </a>
        })
    }).flatten();
    let controls_page_size =
        standalone.then(|| controls.per_page.unwrap_or(crate::core::CATALOG_PER_PAGE));
    let active_filters = if controls.attribute_filters.is_empty() {
        None
    } else {
        let input = StoredValue::new((discovery_base, controls, locale.clone()));
        let fallback = move || {
            input.with_value(|(base, controls, locale)| {
                active_attribute_filter_links(
                    crate::core::active_catalog_attribute_filters(base, controls, &[], &[]),
                    locale.as_deref(),
                )
            })
        };
        Some(view! {
            <Suspense fallback=fallback>
                {move || {
                    let options = catalog_options.get().and_then(Result::ok);
                    let facets = catalog_facets.get().flatten().and_then(Result::ok);
                    input.with_value(|(base, controls, locale)| {
                        active_attribute_filter_links(
                            crate::core::active_catalog_attribute_filters(
                                base, controls,
                                facets.as_deref().unwrap_or_default(),
                                options.as_ref().map(|options| options.attribute_options.as_slice()).unwrap_or_default(),
                            ),
                            locale.as_deref(),
                        )
                    })
                }}
            </Suspense>
        })
    };

    let page_size = controls_page_size.map(|size| {
        let label = t(locale.as_deref(), "product-list-per-page", "Products per page");
        let aria_label = label.clone();
        view! {
            <nav aria-label=aria_label class="flex flex-wrap items-center gap-1">
                <span class="text-sm text-muted-foreground">{label}":"</span>
                {crate::core::CATALOG_PAGE_SIZES.into_iter().map(|choice| {
                    let option_label = crate::i18n::format(
                        locale.as_deref(), "product-list-per-page-option",
                        Some(&rustok_ui_i18n::fluent_args!("size" => choice.to_string())),
                        &format!("{choice} products per page"),
                    );
                    if choice == size {
                        return view! {
                            <span aria-current="true" class=button_classes(ButtonVariant::Secondary, Size::Sm, None)>
                                <span class="sr-only">{option_label}</span><span aria-hidden="true">{choice}</span>
                            </span>
                        }.into_any();
                    }
                    let mut fields = navigation_fields.clone();
                    fields.push(crate::core::catalog_page_size_field(Some(choice)));
                    let href = apply_ui_query_pairs(&module_route_base, &fields);
                    view! {
                        <a data-product-catalog-link="" href=href aria-label=option_label
                            class=button_classes(ButtonVariant::Outline, Size::Sm, None)>{choice}</a>
                    }.into_any()
                }).collect_view()}
            </nav>
        }
    });
    let results_title = view_model.title;
    let total_label = view_model.total_label;
    let toolbar = view! {
        <div class="flex flex-wrap items-start justify-between gap-2 rounded-lg border border-border bg-card px-4 py-3">
            <div class="flex flex-wrap items-baseline gap-x-2 pt-1">
                <h3 class="text-sm font-semibold text-card-foreground">{results_title}</h3>
                <span class="text-sm text-muted-foreground">{total_label}</span>
            </div>
            <div class="ms-auto flex min-w-0 flex-wrap items-start gap-2">
                <CatalogSortMenu route_context=route_context.clone() catalog_base=module_route_base.clone() />
                {page_size}
                <nav aria-label=layout_label class="flex flex-wrap gap-1">
                    <a data-product-catalog-link="" href=grid_href aria-current=(!list_view).then_some("true")
                        class=button_classes(if list_view { ButtonVariant::Outline } else { ButtonVariant::Secondary }, Size::Sm, None)>{grid_label}</a>
                    <a data-product-catalog-link="" href=list_href aria-current=list_view.then_some("true")
                        class=button_classes(if list_view { ButtonVariant::Secondary } else { ButtonVariant::Outline }, Size::Sm, None)>{list_label}</a>
                </nav>
            </div>
        </div>
    };

    if view_model.show_empty_state {
        let previous = if reset_filters.is_some() {
            None
        } else {
            previous
        };
        let empty_message = if previous.is_some() {
            pagination.empty_page
        } else {
            view_model.empty_message
        };
        return view! {
            <div class="space-y-4" data-product-catalog-results-loaded="">
                {applied_search}
                {tag_filter}
                {brand_filter}
                {price_filter}
                {active_filters}
                {toolbar}
                <article class="space-y-2 rounded-3xl border border-dashed border-border p-8 text-center text-sm text-muted-foreground">
                    <p>{empty_message}</p>
                    {previous.map(|href| view! { <a class="underline" data-product-catalog-link="" data-product-catalog-page="" href=href>{pagination.first_page}</a> })}
                    {reset_filters.map(|href| view! {
                        <a data-product-catalog-link="" href=href class=button_classes(ButtonVariant::Outline, Size::Sm, Some("h-auto whitespace-normal"))>
                            {t(locale.as_deref(), "product-list-reset-search-and-filters", "Reset search and filters")}
                        </a>
                    })}
                </article>
            </div>
        }.into_any();
    }

    let has_links = previous.is_some() || next.is_some();
    let number_links = has_links.then(|| {
        let items = catalog_numbered_pages(catalog.page, catalog.per_page, catalog.total,
            catalog.has_next, catalog.items.len());
        if let Some(items) = items {
            items.into_iter().map(|item| match item {
                Some(page) => {
                    let label = crate::i18n::format(locale.as_deref(), "product-list-page-number",
                        Some(&rustok_ui_i18n::fluent_args!("page" => page.to_string())),
                        &format!("Page {page}"));
                    if page as u64 == catalog.page {
                        return view! {
                            <li>
                                <span aria-current="page" class=button_classes(ButtonVariant::Secondary, Size::Sm,
                                    Some("min-w-9 px-2 tabular-nums"))>
                                    <span class="sr-only">{label}</span><span aria-hidden="true">{page}</span>
                                </span>
                            </li>
                        }.into_any();
                    }
                    let href = page_href(page as u64);
                    view! {
                        <li><a data-product-catalog-link="" data-product-catalog-page="" href=href aria-label=label
                            class=button_classes(ButtonVariant::Outline, Size::Sm,
                                Some("min-w-9 px-2 tabular-nums"))>{page}</a></li>
                    }.into_any()
                }
                None => view! {
                    <li aria-hidden="true" class="px-1 text-muted-foreground">"…"</li>
                }.into_any(),
            }).collect_view().into_any()
        } else {
            view! {
                <li><span aria-current="page" class="px-2 tabular-nums">{catalog.page}</span></li>
            }.into_any()
        }
    });
    let price_missing_label = view_model.price_missing_label;
    let mut catalog_query = navigation_fields;
    catalog_query.push(crate::core::catalog_navigation_page(catalog.page));

    view! {
        <div class="space-y-4" data-product-catalog-results-loaded="">
            {applied_search}
            {tag_filter}
            {brand_filter}
            {price_filter}
            {active_filters}
            {toolbar}
            <CatalogCardGrid items=view_model.items locale price_missing_label
                catalog_query=catalog_query.to_vec() list=list_view />
            {has_links.then(|| view! {
                <nav aria-label=pagination.navigation>
                    <ul class="flex flex-wrap items-center gap-2">
                        {previous.map(|href| view! {
                            <li><a data-product-catalog-link="" data-product-catalog-page="" href=href rel="prev"
                                class=button_classes(ButtonVariant::Outline, Size::Sm, None)>{pagination.previous_page}</a></li>
                        })}
                        {number_links}
                        {next.map(|href| view! {
                            <li><a data-product-catalog-link="" data-product-catalog-page="" href=href rel="next"
                                class=button_classes(ButtonVariant::Outline, Size::Sm, None)>{pagination.next_page}</a></li>
                        })}
                    </ul>
                </nav>
            })}
        </div>
    }.into_any()
}

fn active_attribute_filter_links(
    filters: Vec<crate::core::ActiveCatalogAttributeFilter>,
    locale: Option<&str>,
) -> AnyView {
    if filters.is_empty() {
        return ().into_any();
    }
    let locale = locale.map(str::to_owned);
    let heading = t(
        locale.as_deref(),
        "product-list-active-filters",
        "Active filters",
    );
    let aria_label = heading.clone();
    view! {
        <nav aria-label=aria_label class="min-w-0 space-y-2">
            <p class="text-sm font-medium text-foreground">{heading}</p>
            <ul class="flex flex-wrap gap-2">
                {filters.into_iter().map(|filter| {
                    let label = format!("{}: {}", filter.code_label, filter.value_label);
                    let remove = crate::i18n::format(
                        locale.as_deref(), "product-list-remove-filter",
                        Some(&rustok_ui_i18n::fluent_args!("filter" => label.clone())),
                        &format!("Remove filter: {label}"),
                    );
                    view! {
                        <li class="min-w-0 max-w-full">
                            <a data-product-catalog-link="" href=filter.remove_href aria-label=remove
                                class=button_classes(ButtonVariant::Outline, Size::Sm,
                                    Some("h-auto max-w-full whitespace-normal text-start [overflow-wrap:anywhere]"))>
                                <span class="min-w-0">
                                    <bdi dir="auto">{filter.code_label}</bdi>": "
                                    <bdi dir="auto">{filter.value_label}</bdi>
                                </span>
                                <Icon name=IconName::X size=14 class="shrink-0" />
                            </a>
                        </li>
                    }
                }).collect_view()}
            </ul>
        </nav>
    }.into_any()
}

#[component]
fn CatalogCardGrid(
    items: Vec<crate::core::ProductCatalogRailItemViewModel>,
    #[prop(optional_no_strip)] locale: Option<String>,
    price_missing_label: String,
    #[prop(optional)] catalog_query: Vec<(&'static str, Option<String>)>,
    #[prop(optional)] preview: bool,
    #[prop(optional)] list: bool,
) -> impl IntoView {
    let sale_label = t(locale.as_deref(), "product-list-sale", "Sale");
    let bundle_label = t(locale.as_deref(), "product-selected-bundle", "Bundle");
    view! {
        <ul role="list" class=if list { "grid grid-cols-1 gap-3" } else { "grid grid-cols-2 gap-3 sm:grid-cols-3 sm:gap-4 xl:grid-cols-4" }>
            {items.into_iter().map(|product| {
                let href = format!("{}#product-details", apply_ui_query_pairs(&product.href, &catalog_query));
                let sale = product.on_sale.then(|| sale_label.clone());
                let bundle = product.is_bundle.then(|| bundle_label.clone());
                let price_missing_label = price_missing_label.clone();
                view! {
                    <li class="min-w-0">
                        <article class="h-full">
                            <Card class="h-full gap-0! overflow-hidden rounded-lg py-0! transition hover:border-primary/50 focus-within:border-primary">
                                <a href=href class=if list { "group flex h-full min-w-0 items-stretch rounded-lg -outline-offset-2 focus-visible:outline-2 focus-visible:outline-ring" } else { "group flex h-full flex-col rounded-lg -outline-offset-2 focus-visible:outline-2 focus-visible:outline-ring" }>
                                    <div class=if list { "relative flex aspect-square w-24 shrink-0 self-center items-center justify-center bg-muted/30 p-2 sm:w-36 sm:p-3" } else { "relative flex aspect-square items-center justify-center bg-muted/30 p-3 sm:p-5" }>
                                        {if let Some(image_url) = product.image_url {
                                            view! {
                                                <img class="h-full w-full object-contain" src=image_url alt=product.image_alt loading="lazy" />
                                            }.into_any()
                                        } else {
                                            view! { <Icon name=IconName::Package size=40 class="text-muted-foreground" /> }.into_any()
                                        }}
                                        {if sale.is_some() || bundle.is_some() {
                                            view! {
                                                <div class="absolute inset-s-2 top-2 flex flex-wrap gap-1">
                                                    {sale.map(|label| view! {
                                                        <span class="rounded bg-destructive px-1.5 py-0.5 text-xs font-medium text-destructive-foreground">{label}</span>
                                                    })}
                                                    {bundle.map(|label| view! {
                                                        <span class="rounded bg-secondary px-1.5 py-0.5 text-xs font-medium text-secondary-foreground">{label}</span>
                                                    })}
                                                </div>
                                            }.into_any()
                                        } else {
                                            ().into_any()
                                        }}
                                    </div>
                                    <CardContent class=if list {
                                        "flex min-w-0 flex-1 flex-col justify-center gap-1 p-3! sm:flex-row sm:items-center sm:justify-between sm:gap-4 sm:p-4!"
                                    } else {
                                        "flex min-w-0 flex-1 flex-col gap-1 p-3! sm:p-4!"
                                    }>
                                        <div class="flex min-w-0 flex-col gap-1">
                                            <p class="break-words text-xs text-muted-foreground">{product.vendor}</p>
                                            {if preview {
                                                view! { <h3 class="line-clamp-2 break-words text-sm font-semibold text-card-foreground group-hover:underline group-focus-visible:underline">{product.title}</h3> }.into_any()
                                            } else {
                                                view! { <h4 class="line-clamp-2 break-words text-sm font-semibold text-card-foreground group-hover:underline group-focus-visible:underline">{product.title}</h4> }.into_any()
                                            }}
                                        </div>
                                        <div class=if list {
                                            "flex min-w-0 flex-wrap items-baseline gap-x-2 pt-1 sm:max-w-[40%] sm:justify-end sm:pt-0 sm:text-end"
                                        } else {
                                            "mt-auto flex flex-wrap items-baseline gap-x-2 pt-2"
                                        }>
                                            {match product.price_label {
                                                Some(price_label) => view! {
                                                    <span class="break-words text-sm font-bold tabular-nums text-card-foreground">{price_label}</span>
                                                }.into_any(),
                                                None => view! {
                                                    <span class="text-xs text-muted-foreground">{price_missing_label}</span>
                                                }.into_any(),
                                            }}
                                            {product.compare_at_price_label.map(|label| view! {
                                                <del class="text-xs tabular-nums text-muted-foreground">{label}</del>
                                            })}
                                        </div>
                                    </CardContent>
                                </a>
                            </Card>
                        </article>
                    </li>
                }
            }).collect_view()}
        </ul>
    }
}

#[component]
fn ShopPreviewError(
    locale: String,
    categories: bool,
    error: transport::ProductTransportError,
) -> impl IntoView {
    let label = if categories {
        t(
            Some(&locale),
            "product-shop-categories-error",
            "Categories could not be loaded.",
        )
    } else {
        t(
            Some(&locale),
            "product-shop-products-error",
            "Products could not be loaded.",
        )
    };
    view! {
        <div class="space-y-2">
            <ProductTransportErrorMessage context=label error />
            <a href="" class="text-sm underline">
                {t(Some(&locale), "product-shop-retry", "Try again")}
            </a>
        </div>
    }
}

/// A plain Product catalog GET, independent of the Shop landing artifact.
#[component]
pub fn ShopCatalogSearch(locale: String, catalog_href: String) -> impl IntoView {
    let labels = build_catalog_search_labels(Some(&locale));
    let submit = t(
        Some(&locale),
        "product-shop-search-submit",
        "Search catalog",
    );
    let aria_label = submit.clone();
    view! {
        <form method="get" action=catalog_href role="search" aria-label=aria_label
            class="flex max-w-2xl flex-col gap-2 sm:flex-row">
            <Input r#type="search" name="search" required=true aria_label=labels.search_label
                placeholder=labels.search_placeholder class="min-h-11 w-full min-w-0 bg-background" />
            <Button r#type="submit" size=Size::Lg class="min-h-11">
                <Icon name=IconName::Search />
                {submit}
            </Button>
        </form>
    }
}

/// Small Product-owned landing preview, without catalog filters, paging
/// or the catalog route's selected-product detail/quote reads.
#[component]
pub fn ShopCatalogPreview(locale: String, catalog_href: String) -> impl IntoView {
    view! {
        <div class="space-y-6">
            <ShopCatalogCategories locale=locale.clone() catalog_href=catalog_href.clone() />
            <ShopNewProducts locale catalog_href />
        </div>
    }
}

/// Linked structural roots, using only the Product category directory.
#[component]
pub fn ShopCatalogCategories(locale: String, catalog_href: String) -> impl IntoView {
    let locale = StoredValue::new(locale);
    let catalog_href = StoredValue::new(catalog_href);
    let categories =
        Resource::new_blocking(move || locale.get_value(), transport::fetch_shop_categories);
    let loading = move || {
        locale.with_value(|locale| t(Some(locale), "product-shop-loading", "Loading catalog…"))
    };
    view! {
        <Suspense fallback=move || view! { <p role="status" class="text-sm text-muted-foreground">{loading()}</p> }>
            {move || Suspend::new(async move {
                let locale = locale.get_value();
                match categories.await {
                    Ok(options) => {
                        let cards = catalog_href.with_value(|href| {
                            crate::core::build_shop_category_cards(href, &options)
                        });
                        if cards.is_empty() {
                            return ().into_any();
                        }
                        let title = t(Some(&locale), "product-shop-categories", "Shop by category");
                        let aria_label = title.clone();
                        view! {
                            <nav aria-label=aria_label class="space-y-3">
                                <h2 class="text-lg font-semibold text-foreground">{title}</h2>
                                <ul class="grid grid-cols-1 list-none gap-3 sm:grid-cols-2 xl:grid-cols-4">
                                    {cards.into_iter().map(|card| view! {
                                        <li class="min-w-0">
                                            <Card class="h-full gap-0! rounded-lg p-3! shadow-none transition-colors hover:border-primary/50 focus-within:border-primary">
                                                <h3>
                                                    <a href=card.root.href class="flex min-h-11 items-center gap-3 rounded-md p-2 text-start text-sm font-semibold hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring">
                                                        <span class="inline-flex size-12 shrink-0 items-center justify-center overflow-hidden rounded-md bg-muted text-muted-foreground">
                                                            {match card.image_url {
                                                                Some(url) => view! {
                                                                    <img src=url alt="" loading="lazy" decoding="async" class="h-full w-full object-cover" />
                                                                }.into_any(),
                                                                None => view! { <Icon name=IconName::Package size=20 /> }.into_any(),
                                                            }}
                                                        </span>
                                                        <span class="min-w-0 flex-1 break-words">{card.root.label}</span>
                                                        <Icon name=IconName::ChevronRight class="text-muted-foreground rtl:rotate-180" />
                                                    </a>
                                                </h3>
                                                {(!card.children.is_empty()).then(|| view! {
                                                    <ul class="mt-1 list-none border-t border-border pt-1">
                                                        {card.children.into_iter().map(|child| view! {
                                                            <li>
                                                                <a href=child.href class="block min-h-9 break-words rounded-sm px-2 py-2 text-sm text-muted-foreground hover:text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring">
                                                                    {child.label}
                                                                </a>
                                                            </li>
                                                        }).collect_view()}
                                                    </ul>
                                                })}
                                            </Card>
                                        </li>
                                    }).collect_view()}
                                </ul>
                            </nav>
                        }.into_any()
                    }
                    Err(error) => view! { <ShopPreviewError locale categories=true error /> }.into_any(),
                }
            })}
        </Suspense>
    }
}

/// Newest published cards (optionally scoped to a category), without detail or quote reads.
#[component]
pub fn ShopNewProducts(
    locale: String,
    catalog_href: String,
    #[prop(default = crate::core::SHOP_PREVIEW_LIMIT)] limit: u64,
    #[prop(optional_no_strip)] category_id: Option<String>,
) -> impl IntoView {
    let limit = crate::core::normalize_shop_preview_limit(limit);
    let request_key = (locale.clone(), limit, category_id.clone());
    let products = Resource::new_blocking(
        move || request_key.clone(),
        |(locale, limit, category_id)| transport::fetch_shop_catalog(locale, limit, category_id),
    );
    // The optional directory lookup uses the same scoped Product owner as the
    // Shop category cards. It never runs for an unfiltered or legacy block.
    let category_directory = category_id.as_ref().map(|_| {
        let category_locale = locale.clone();
        Resource::new_blocking(
            move || category_locale.clone(),
            transport::fetch_shop_categories,
        )
    });
    let category_id = StoredValue::new(category_id);
    let locale = StoredValue::new(locale);
    let catalog_href = StoredValue::new(catalog_href);
    let title =
        locale.with_value(|locale| t(Some(locale), "product-shop-new-products", "New products"));
    let loading = move || {
        locale.with_value(|locale| t(Some(locale), "product-shop-loading", "Loading catalog…"))
    };
    view! {
        <section class="space-y-3">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <h2 class="text-lg font-semibold text-foreground">{title}</h2>
                <div class="flex flex-wrap items-center gap-2">
                    {category_directory.map(|directory| view! {
                        <Suspense fallback=|| ()>
                            {move || Suspend::new(async move {
                                let options = directory.await.ok()?;
                                let id = category_id.get_value()?;
                                let link = catalog_href.with_value(|href| {
                                    crate::core::shop_arrivals_category_link(href, &id, &options)
                                })?;
                                let locale = locale.get_value();
                                let label = crate::i18n::format(
                                    Some(&locale),
                                    "product-shop-browse-category",
                                    Some(&rustok_ui_i18n::fluent_args!("category" => link.label.clone())),
                                    &format!("Category: {}", link.label),
                                );
                                Some(view! {
                                    <a href=link.href class=button_classes(ButtonVariant::Outline, Size::Sm,
                                        Some("h-auto whitespace-normal text-start"))>
                                        {label}
                                    </a>
                                })
                            })}
                        </Suspense>
                    })}
                    <Suspense fallback=|| ()>
                        {move || Suspend::new(async move {
                            let catalog = products.await.ok()?;
                            if catalog.items.is_empty() { return None; }
                            let href = catalog_href.with_value(|href| {
                                crate::catalog_controls::newest_published_catalog_href(href, category_id.get_value())
                            });
                            let label = locale.with_value(|locale| {
                                t(Some(locale), "product-shop-view-all-products", "View all products")
                            });
                            Some(view! {
                                <a href=href class=button_classes(ButtonVariant::Outline, Size::Sm, None)>
                                    {label}
                                    <Icon name=IconName::ChevronRight class="rtl:rotate-180" />
                                </a>
                            })
                        })}
                    </Suspense>
                </div>
            </div>
            <Suspense fallback=move || view! { <p role="status" class="text-sm text-muted-foreground">{loading()}</p> }>
                {move || Suspend::new(async move {
                    let locale = locale.get_value();
                    match products.await {
                        Ok(mut catalog) => {
                            catalog.items.truncate(limit as usize);
                            let view_model = catalog_href.with_value(|href| build_catalog_rail_view_model(
                                href, &catalog.items, catalog.total, Some(&locale),
                                build_product_catalog_rail_labels(Some(&locale)),
                            ));
                            if view_model.show_empty_state {
                                view! { <p class="text-sm text-muted-foreground">{view_model.empty_message}</p> }.into_any()
                            } else {
                                view! { <CatalogCardGrid items=view_model.items locale=Some(locale)
                                    price_missing_label=view_model.price_missing_label preview=true /> }.into_any()
                            }
                        }
                        Err(error) => view! { <ShopPreviewError locale categories=false error /> }.into_any(),
                    }
                })}
            </Suspense>
        </section>
    }
}

#[cfg(all(test, feature = "ssr"))]
mod shop_catalog_search_tests {
    use super::*;

    #[test]
    fn shop_search_renders_a_native_catalog_get_form_for_both_locale_paths() {
        for path in ["/ru/modules/products", "/modules/products"] {
            let html = Owner::new().with(|| {
                view! {
                    <ShopCatalogSearch locale="ru".to_string() catalog_href=path.to_string() />
                }
                .to_html()
            });
            assert!(html.contains("method=\"get\""), "{html}");
            assert!(html.contains(&format!("action=\"{path}\"")), "{html}");
            assert!(html.contains("role=\"search\""), "{html}");
            assert_eq!(html.matches("name=\"search\"").count(), 1, "{html}");
            assert!(html.contains("type=\"search\""), "{html}");
            assert!(html.contains("type=\"submit\""), "{html}");
        }
    }
}
