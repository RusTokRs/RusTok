mod catalog_facets_native;
mod catalog_list_native;
#[cfg(feature = "ssr")]
mod channel_admission;
mod graphql_adapter;
mod graphql_error_safety;
mod native_server_adapter;

use crate::catalog_controls::CatalogListInput;
use crate::core::{CatalogPreviewSelector, FetchRequest, resolve_catalog_preview_selector};
use crate::model::{
    ProductCatalogFacet, ProductCatalogSearchOptions, ProductList, StorefrontProductsData,
};
use rustok_ui_transport::{
    UiTransportError, UiTransportPath, UiTransportResult, execute_selected_transport,
};

pub type ProductTransportError = UiTransportError;
pub type TransportResult<T> = UiTransportResult<T>;

fn selected_transport_path() -> UiTransportPath {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        UiTransportPath::NativeServer
    }
    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        UiTransportPath::Graphql
    }
}

fn storefront_identity_error(message: &'static str) -> ProductTransportError {
    match selected_transport_path() {
        UiTransportPath::NativeServer => ProductTransportError::native("product", message),
        UiTransportPath::Graphql => ProductTransportError::graphql("product", message),
    }
}

async fn fetch_catalog_list(
    request: &FetchRequest,
    controls: CatalogListInput,
    page: u64,
    per_page: u64,
) -> TransportResult<ProductList> {
    let native_locale = request.locale.clone();
    let graphql_locale = request.locale.clone();
    let native_controls = controls.clone();
    let list_context = graphql_error_safety::GraphqlCallContext::fetch_products(request, &controls);
    execute_selected_transport(
        "product",
        selected_transport_path(),
        move || catalog_list_native::fetch_products(native_locale, native_controls, page, per_page),
        move || async move {
            graphql_adapter::fetch_products(graphql_locale, controls, page, per_page)
                .await
                .map_err(|error| list_context.map_error(error))
        },
    )
    .await
}

pub(crate) async fn fetch_shop_categories(
    locale: String,
) -> TransportResult<Vec<crate::model::ProductCatalogCategoryOption>> {
    let native_locale = locale.clone();
    execute_selected_transport(
        "product",
        selected_transport_path(),
        move || native_server_adapter::fetch_shop_categories(native_locale),
        move || async move {
            let context =
                graphql_error_safety::GraphqlCallContext::fetch_catalog_search_options(&locale);
            graphql_adapter::fetch_shop_categories(locale)
                .await
                .map_err(|error| context.map_error(error))
        },
    )
    .await
}

pub(crate) async fn fetch_shop_catalog(
    locale: String,
    limit: u64,
    category_id: Option<String>,
) -> TransportResult<ProductList> {
    let request = FetchRequest {
        locale: Some(locale),
        ..Default::default()
    };
    let controls = CatalogListInput {
        category_id,
        ..CatalogListInput::newest_published()
    };
    fetch_catalog_list(&request, controls, 1, limit).await
}

pub async fn fetch_products(
    request: FetchRequest,
    controls: CatalogListInput,
    page: u64,
) -> TransportResult<StorefrontProductsData> {
    crate::core::validate_fetch_request(&request).map_err(|_| match selected_transport_path() {
        UiTransportPath::NativeServer => {
            ProductTransportError::native("product", "Invalid storefront price context")
        }
        UiTransportPath::Graphql => {
            ProductTransportError::graphql("product", "Invalid storefront price context")
        }
    })?;
    let preview_context =
        graphql_error_safety::GraphqlCallContext::fetch_products(&request, &controls);
    let per_page = controls
        .per_page
        .filter(|size| crate::core::catalog_accepts_page_size(*size))
        .unwrap_or(crate::core::CATALOG_PER_PAGE);
    let products = fetch_catalog_list(&request, controls, page, per_page).await?;
    let selector = resolve_catalog_preview_selector(&request, products.items.first())
        .map_err(|_| storefront_identity_error("Invalid Product identifier"))?;
    let selected_product = match selector {
        Some(selector) => {
            let (product_id, handle) = match selector {
                CatalogPreviewSelector::ProductId(id) => (Some(id), None),
                CatalogPreviewSelector::Handle(handle) => (None, Some(handle)),
            };
            let native_handle = handle.clone();
            let native_locale = request.locale.clone();
            let native_currency = request.currency_code.clone();
            execute_selected_transport(
                "product",
                selected_transport_path(),
                move || {
                    native_server_adapter::fetch_product_detail(
                        product_id,
                        native_handle,
                        native_locale,
                        native_currency,
                        false,
                        true,
                    )
                },
                move || async move {
                    graphql_adapter::fetch_product_detail(
                        product_id,
                        handle,
                        request.locale,
                        request.currency_code,
                        false,
                        true,
                    )
                    .await
                    .map_err(|error| preview_context.map_error(error))
                },
            )
            .await
            .and_then(|product| {
                if let (Some(id), Some(product)) = (product_id, product.as_ref())
                    && product.id != id.to_string()
                {
                    return Err(storefront_identity_error(
                        "Product response identity mismatch",
                    ));
                }
                Ok(product)
            })
        }
        None => Ok(None),
    };
    Ok(StorefrontProductsData {
        products,
        selected_product,
    })
}

#[cfg(target_arch = "wasm32")]
pub(super) async fn refresh_recommendation_prices(
    product_id: uuid::Uuid,
    locale: Option<String>,
    currency: Option<String>,
) -> TransportResult<rustok_product_relations_storefront::ProductRecommendations> {
    let native_locale = locale.clone();
    let native_currency = currency.clone();
    let detail = execute_selected_transport(
        "product",
        selected_transport_path(),
        move || {
            native_server_adapter::fetch_product_detail(
                Some(product_id),
                None,
                native_locale,
                native_currency,
                true,
                false,
            )
        },
        move || {
            graphql_adapter::fetch_product_detail(
                Some(product_id),
                None,
                locale,
                currency,
                true,
                false,
            )
        },
    )
    .await?;
    let Some(product) = detail else {
        return Ok(rustok_product_relations_storefront::ProductRecommendations::default());
    };
    if product.id != product_id.to_string() {
        return Err(storefront_identity_error(
            "Product recommendation response identity mismatch",
        ));
    }
    Ok(
        rustok_product_relations_storefront::ProductRecommendations {
            related: product.related_products,
            accessories: product.accessories,
        },
    )
}

/// Facet bucket counts for the requested attribute codes on the selected transport path.
pub async fn fetch_catalog_facets(
    locale: String,
    controls: CatalogListInput,
    facet_codes: Vec<String>,
) -> TransportResult<Vec<ProductCatalogFacet>> {
    let native_locale = locale.clone();
    let native_controls = controls.clone();
    let native_facet_codes = facet_codes.clone();
    execute_selected_transport(
        "product",
        selected_transport_path(),
        move || {
            catalog_facets_native::fetch_catalog_facets(
                Some(native_locale),
                native_controls,
                native_facet_codes,
            )
        },
        move || async move {
            let context = graphql_error_safety::GraphqlCallContext::fetch_catalog_facets(
                Some(locale.as_str()),
                &controls,
                facet_codes.as_slice(),
            );
            graphql_adapter::fetch_catalog_facets(Some(locale), controls, facet_codes)
                .await
                .map_err(|error| context.map_error(error))
        },
    )
    .await
}

pub(crate) async fn fetch_catalog_brands(
    locale: Option<String>,
    search: Option<String>,
) -> TransportResult<Option<crate::model::CatalogBrandDirectory>> {
    let native_locale = locale.clone();
    let native_search = search.clone();
    execute_selected_transport(
        "product",
        selected_transport_path(),
        move || native_server_adapter::fetch_catalog_brands(native_locale, native_search),
        move || async move {
            let context = graphql_error_safety::GraphqlCallContext::fetch_catalog_brands(
                locale.as_deref(),
                search.as_deref(),
            );
            graphql_adapter::fetch_catalog_brands(locale, search)
                .await
                .map_err(|error| context.map_error(error))
        },
    )
    .await
}

pub async fn fetch_catalog_search_options(
    locale: String,
) -> TransportResult<ProductCatalogSearchOptions> {
    let native_locale = locale.clone();
    execute_selected_transport(
        "product",
        selected_transport_path(),
        move || native_server_adapter::fetch_catalog_search_options(native_locale),
        move || async move {
            let context =
                graphql_error_safety::GraphqlCallContext::fetch_catalog_search_options(&locale);
            graphql_adapter::fetch_catalog_search_options(locale)
                .await
                .map_err(|error| context.map_error(error))
        },
    )
    .await
}

pub(crate) async fn fetch_buyer_quote(
    request: crate::core::buyer::BuyerQuoteRequest,
) -> TransportResult<crate::model::ProductPricingDetail> {
    crate::core::buyer::validate_quote_request(&request).map_err(
        |_| match selected_transport_path() {
            UiTransportPath::NativeServer => {
                ProductTransportError::native("product", "Invalid buyer quote request")
            }
            UiTransportPath::Graphql => {
                ProductTransportError::graphql("product", "Invalid buyer quote request")
            }
        },
    )?;
    let native = request.clone();
    execute_selected_transport(
        "product",
        selected_transport_path(),
        move || native_server_adapter::fetch_buyer_quote(native),
        move || async move {
            let context = graphql_error_safety::GraphqlCallContext::fetch_buyer_quote(&request);
            graphql_adapter::fetch_buyer_quote(request)
                .await
                .map_err(|error| context.map_error(error))
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use native_server_adapter::ApiError;

    use super::*;

    #[test]
    fn selected_transport_matches_the_compiled_runtime_profile() {
        #[cfg(any(feature = "ssr", feature = "hydrate"))]
        assert_eq!(selected_transport_path(), UiTransportPath::NativeServer);

        #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
        assert_eq!(selected_transport_path(), UiTransportPath::Graphql);
    }

    #[test]
    fn transport_path_serializes_as_stable_snake_case() {
        let serialized = serde_json::to_string(&ProductTransportError::fallback_failed(
            "product",
            ApiError::ServerFn("server function unavailable".to_string()),
            ApiError::Graphql("network unavailable".to_string()),
        ))
        .expect("transport error should serialize");

        assert!(serialized.contains(r#""failed_path":"graphql""#));
        assert!(serialized.contains(r#""fallback_attempted":true"#));
    }

    #[test]
    fn failed_fallback_keeps_both_path_errors() {
        let error = ProductTransportError::fallback_failed(
            "product",
            ApiError::ServerFn("server function unavailable".to_string()),
            ApiError::Graphql("network unavailable".to_string()),
        );

        assert_eq!(
            error.failed_path,
            rustok_ui_transport::UiTransportPath::Graphql
        );
        assert!(error.fallback_attempted);
        assert_eq!(
            error.native_error,
            Some("server function unavailable".to_string())
        );
        assert_eq!(error.graphql_error, Some("network unavailable".to_string()));
        assert!(
            error
                .to_string()
                .contains("native_server=server function unavailable")
        );
        assert!(error.to_string().contains("graphql=network unavailable"));
    }
}
