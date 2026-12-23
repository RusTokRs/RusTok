#![allow(clippy::too_many_arguments)]

use leptos::prelude::*;

#[cfg(feature = "ssr")]
use rustok_product::StorefrontProductListQueryExt;

use crate::catalog_controls::CatalogListInput;
use crate::model::ProductCatalogFacet;
#[cfg(feature = "ssr")]
use crate::model::ProductCatalogFacetValue;

use super::native_server_adapter::ApiError;

#[cfg(feature = "ssr")]
const PRODUCT_STOREFRONT_FACETS_OPERATION: &str = "storefront_catalog_facets";

#[cfg(feature = "ssr")]
fn map_product_service_error(
    error: rustok_product::CommerceError,
    operation: &'static str,
) -> ServerFnError {
    ServerFnError::new(
        rustok_product::map_product_public_error(
            &error,
            operation,
            "product_storefront_catalog_facets_native",
        )
        .to_string(),
    )
}

/// Maps the owner-resolved facet contract into the storefront facet model.
#[cfg(feature = "ssr")]
fn map_owner_catalog_facets(
    facets: Vec<rustok_product::StorefrontCatalogFacet>,
) -> Vec<ProductCatalogFacet> {
    facets
        .into_iter()
        .map(|facet| ProductCatalogFacet {
            code: facet.code,
            label: facet.label,
            value_type: facet.value_type,
            is_localized: facet.is_localized,
            is_enumerable: facet.is_enumerable,
            is_truncated: facet.is_truncated,
            total_products: facet.total_products,
            values: facet
                .values
                .into_iter()
                .map(|value| ProductCatalogFacetValue {
                    value: value.value,
                    label: value.label,
                    count: value.count,
                })
                .collect(),
        })
        .collect()
}

#[server(prefix = "/api/fn", endpoint = "product/storefront/catalog-facets", client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn storefront_catalog_facets_native(
    locale: Option<String>,
    search: Option<String>,
    category_id: Option<String>,
    #[server(default)] tag_id: Option<uuid::Uuid>,
    #[server(default)] brand_id: Option<uuid::Uuid>,
    sort_by: Option<String>,
    sort_direction: Option<String>,
    attribute_filters: Vec<String>,
    #[server(default)] currency_code: Option<String>,
    #[server(default)] min_price: Option<String>,
    #[server(default)] max_price: Option<String>,
    facet_codes: Vec<String>,
) -> Result<Vec<ProductCatalogFacet>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_product::StorefrontProductListQuery;
        if tag_id.is_some_and(|id| id.is_nil()) {
            return Err(ServerFnError::new("Invalid catalog tag selector"));
        }

        let scope =
            super::native_server_adapter::product_buyer_scope(PRODUCT_STOREFRONT_FACETS_OPERATION)
                .await?;
        let requested_locale = scope.locale(locale.as_deref());
        super::native_server_adapter::require_admitted_catalog_brand(
            &scope,
            brand_id,
            &requested_locale,
        )
        .await?;
        let public_channel_slug = scope.request.channel_slug.clone();
        let price_filter = rustok_product::StorefrontPriceFilter::from_wire(
            currency_code.as_deref(),
            min_price.as_deref(),
            max_price.as_deref(),
        )
        .map_err(super::native_server_adapter::map_product_port_error)?;
        super::native_server_adapter::catalog_price_filter_probe(
            &scope,
            false,
            price_filter.is_some(),
        )
        .await?;
        let mut list_query = StorefrontProductListQuery::try_from_transport_with_attribute_filters(
            search,
            category_id,
            sort_by,
            sort_direction,
            attribute_filters,
        )
        .map_err(|error| map_product_service_error(error, "storefront_catalog_facets_input"))?
        .with_tag_id(tag_id);
        if price_filter.is_some() {
            list_query = list_query
                .with_currency_code(currency_code)
                .map_err(|error| {
                    map_product_service_error(error, "storefront_catalog_facets_input")
                })?
                .with_price_filter(price_filter.clone());
        }
        let facets = super::native_server_adapter::product_read_call(
            &scope,
            super::native_server_adapter::product_read_port(&scope)?
                .load_storefront_catalog_facets(
                    super::native_server_adapter::product_read_context(
                        &scope,
                        requested_locale.clone(),
                        public_channel_slug.clone(),
                    ),
                    rustok_product::StorefrontCatalogFacetsRequest {
                        brand_id,
                        locale: Some(requested_locale),
                        fallback_locale: Some(scope.tenant.default_locale.clone()),
                        public_channel_slug,
                        query: list_query,
                        facet_codes,
                    },
                ),
        )
        .await
        .map_err(super::native_server_adapter::map_product_port_error)?;

        if facets
            .iter()
            .any(|facet| facet.applied_brand_id != brand_id)
        {
            return Err(ServerFnError::new(
                "Product did not confirm the requested brand scope",
            ));
        }
        if facets
            .iter()
            .any(|facet| facet.applied_price_filter != price_filter)
        {
            return Err(ServerFnError::new(
                "Product did not confirm the requested price filter",
            ));
        }
        Ok(map_owner_catalog_facets(facets))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (
            locale,
            search,
            category_id,
            tag_id,
            brand_id,
            sort_by,
            sort_direction,
            attribute_filters,
            currency_code,
            min_price,
            max_price,
            facet_codes,
        );
        Err(ServerFnError::new(
            "product/storefront/catalog-facets requires the `ssr` feature",
        ))
    }
}

pub async fn fetch_catalog_facets(
    locale: Option<String>,
    controls: CatalogListInput,
    facet_codes: Vec<String>,
) -> Result<Vec<ProductCatalogFacet>, ApiError> {
    let facets = storefront_catalog_facets_native(
        locale,
        controls.search,
        controls.category_id,
        controls.tag_id,
        controls.brand_id,
        controls.sort_by,
        controls.sort_direction,
        controls.attribute_filters,
        controls.currency_code,
        controls.min_price,
        controls.max_price,
        facet_codes,
    )
    .await
    .map_err(ApiError::from)?;
    Ok(facets)
}
