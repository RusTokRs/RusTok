mod catalog_facets_native;
mod catalog_list_native;
mod graphql_adapter;
mod graphql_error_safety;
mod native_server_adapter;

use crate::catalog_controls::CatalogListInput;
use crate::core::{FetchRequest, resolve_catalog_preview_handle};
use crate::model::{ProductCatalogFacet, ProductCatalogSearchOptions, StorefrontProductsData};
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

pub async fn fetch_products(
    request: FetchRequest,
    controls: CatalogListInput,
) -> TransportResult<StorefrontProductsData> {
    crate::core::validate_fetch_request(&request).map_err(|_| match selected_transport_path() {
        UiTransportPath::NativeServer => {
            ProductTransportError::native("product", "Invalid storefront price context")
        }
        UiTransportPath::Graphql => {
            ProductTransportError::graphql("product", "Invalid storefront price context")
        }
    })?;
    let native_locale = request.locale.clone();
    let graphql_locale = request.locale.clone();
    let native_controls = controls.clone();
    let list_context =
        graphql_error_safety::GraphqlCallContext::fetch_products(&request, &controls);
    let preview_context =
        graphql_error_safety::GraphqlCallContext::fetch_products(&request, &controls);
    let products = execute_selected_transport(
        "product",
        selected_transport_path(),
        move || catalog_list_native::fetch_products(native_locale, native_controls),
        move || async move {
            graphql_adapter::fetch_products(graphql_locale, controls)
                .await
                .map_err(|error| list_context.map_error(error))
        },
    )
    .await?;
    let selected_handle = resolve_catalog_preview_handle(
        request.selected_handle.as_deref(),
        products.items.first().map(|item| item.handle.as_str()),
    );
    let selected_product = match selected_handle.clone() {
        Some(handle) => {
            let native_handle = handle.clone();
            let native_locale = request.locale.clone();
            execute_selected_transport(
                "product",
                selected_transport_path(),
                move || native_server_adapter::fetch_product_detail(native_handle, native_locale),
                move || async move {
                    graphql_adapter::fetch_product_detail(handle, request.locale)
                        .await
                        .map_err(|error| preview_context.map_error(error))
                },
            )
            .await
        }
        None => Ok(None),
    };
    Ok(StorefrontProductsData {
        products,
        selected_product,
        selected_handle,
    })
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
