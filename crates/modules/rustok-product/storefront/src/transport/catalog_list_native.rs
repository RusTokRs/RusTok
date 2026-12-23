use leptos::prelude::*;

use crate::catalog_controls::CatalogListInput;
use crate::model::ProductList;
#[cfg(feature = "ssr")]
use crate::model::{ProductImage, ProductListItem, ProductListPrice};
#[cfg(feature = "ssr")]
use rustok_product::StorefrontProductListQueryExt;

#[cfg(feature = "ssr")]
use super::native_server_adapter;
use super::native_server_adapter::ApiError;

#[cfg(feature = "ssr")]
const PRODUCT_STOREFRONT_CATALOG_OPERATION: &str = "storefront_catalog_list";

pub async fn fetch_products(
    locale: Option<String>,
    controls: CatalogListInput,
    page: u64,
    per_page: u64,
) -> Result<ProductList, ApiError> {
    storefront_catalog_list_native(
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
        Some(controls.probe_price_filter),
        page,
        Some(per_page),
    )
    .await
    .map_err(ApiError::from)
}

#[cfg(feature = "ssr")]
fn map_product_service_error(
    error: rustok_product::CommerceError,
    operation: &'static str,
) -> ServerFnError {
    ServerFnError::new(
        rustok_product::map_product_public_error(
            &error,
            operation,
            "product_storefront_catalog_list_native",
        )
        .to_string(),
    )
}

#[cfg(feature = "ssr")]
fn map_product_list(value: rustok_product::StorefrontProductList) -> ProductList {
    ProductList {
        price_filter_available: value.price_filter_available,
        items: value
            .items
            .into_iter()
            .map(|item| ProductListItem {
                id: item.id.to_string(),
                status: item.status.to_string(),
                title: item.title,
                handle: item.handle,
                seller_id: item.seller_id,
                vendor: item.vendor,
                product_type: item.product_type,
                tags: item.tags,
                primary_image: item.primary_image.map(map_owner_product_image),
                price_from: item.price_from.map(map_owner_product_list_price),
                created_at: item.created_at.to_rfc3339(),
                published_at: item.published_at.map(|value| value.to_rfc3339()),
            })
            .collect(),
        total: value.total,
        page: value.page,
        per_page: value.per_page,
        has_next: value.has_next,
    }
}

#[server(prefix = "/api/fn", endpoint = "product/storefront/catalog-list", client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn storefront_catalog_list_native(
    locale: Option<String>,
    search: Option<String>,
    category_id: Option<String>,
    #[server(default)] tag_id: Option<uuid::Uuid>,
    #[server(default)] brand_id: Option<uuid::Uuid>,
    sort_by: Option<String>,
    sort_direction: Option<String>,
    #[server(default)] attribute_filters: Vec<String>,
    currency_code: Option<String>,
    #[server(default)] min_price: Option<String>,
    #[server(default)] max_price: Option<String>,
    #[server(default)] probe_price_filter: Option<bool>,
    page: u64,
    #[server(default)] per_page: Option<u64>,
) -> Result<ProductList, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_product::StorefrontProductListQuery;
        if tag_id.is_some_and(|id| id.is_nil()) {
            return Err(ServerFnError::new("Invalid catalog tag selector"));
        }

        let per_page = per_page.unwrap_or(crate::core::CATALOG_PER_PAGE);
        if !crate::core::catalog_accepts_page_size(per_page)
            && !crate::core::is_shop_preview_limit(per_page)
        {
            return Err(ServerFnError::new(
                "Unsupported storefront catalog page size",
            ));
        }
        let scope =
            native_server_adapter::product_buyer_scope(PRODUCT_STOREFRONT_CATALOG_OPERATION)
                .await?;
        let requested_locale = scope.locale(locale.as_deref());
        native_server_adapter::require_admitted_catalog_brand(&scope, brand_id, &requested_locale)
            .await?;
        let public_channel_slug = scope.request.channel_slug.clone();
        let price_filter = rustok_product::StorefrontPriceFilter::from_wire(
            currency_code.as_deref(),
            min_price.as_deref(),
            max_price.as_deref(),
        )
        .map_err(native_server_adapter::map_product_port_error)?;
        let probe_price_filter = native_server_adapter::catalog_price_filter_probe(
            &scope,
            probe_price_filter.unwrap_or(false),
            price_filter.is_some(),
        )
        .await?;
        let list_query = StorefrontProductListQuery::try_from_transport_with_attribute_filters(
            search,
            category_id,
            sort_by,
            sort_direction,
            attribute_filters,
        )
        .map_err(|error| map_product_service_error(error, "storefront_catalog_list_input"))?
        .with_tag_id(tag_id)
        .with_pagination(page, per_page)
        .with_price_filter(price_filter)
        .with_price_filter_probe(probe_price_filter)
        .with_currency_code(currency_code)
        .map_err(|error| map_product_service_error(error, "storefront_catalog_list_input"))?;
        let list_runtime = scope
            .host
            .shared_get::<Option<rustok_product_ports::ProductStorefrontCatalogListRuntime>>()
            .flatten()
            .ok_or_else(rustok_product_ports::ProductStorefrontCatalogListRuntime::missing_binding)
            .map_err(native_server_adapter::map_product_port_error)?;
        let traceparent = leptos_axum::extract::<rustok_api::RequestTraceParent>()
            .await
            .ok()
            .and_then(rustok_api::RequestTraceParent::into_inner);
        let mut context = native_server_adapter::product_read_context(
            &scope,
            requested_locale.clone(),
            public_channel_slug.clone(),
        );
        context.traceparent = traceparent;
        let mut products = native_server_adapter::product_read_call(
            &scope,
            list_runtime.list_filtered_published_products(
                context,
                rustok_product::FilteredPublishedProductsRequest {
                    brand_id,
                    locale: Some(requested_locale.clone()),
                    fallback_locale: Some(scope.tenant.default_locale.clone()),
                    public_channel_slug,
                    query: list_query,
                },
            ),
        )
        .await
        .map_err(native_server_adapter::map_product_port_error)?;

        if products.applied_brand_id != brand_id {
            return Err(ServerFnError::new(
                "Product did not confirm the requested brand scope",
            ));
        }

        if !probe_price_filter {
            products.price_filter_available = None;
        }
        native_server_adapter::resolve_image_urls(
            &scope,
            &requested_locale,
            products.items.iter_mut().filter_map(|item| {
                item.primary_image
                    .as_mut()
                    .map(|image| (image.media_id, &mut image.url))
            }),
        )
        .await;
        Ok(map_product_list(products))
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
            probe_price_filter,
            page,
            per_page,
        );
        Err(ServerFnError::new(
            "product/storefront/catalog-list requires the `ssr` feature",
        ))
    }
}

/// Maps the owner-resolved catalog-card image into the storefront model.
#[cfg(feature = "ssr")]
pub(crate) fn map_owner_product_image(
    value: rustok_product::StorefrontProductListImage,
) -> ProductImage {
    ProductImage {
        id: None,
        media_id: value.media_id.to_string(),
        url: value.url,
        alt_text: value.alt_text,
        position: value.position,
    }
}

/// Maps the owner-resolved catalog-card price snapshot into the storefront model.
#[cfg(feature = "ssr")]
pub(crate) fn map_owner_product_list_price(
    value: rustok_product::StorefrontProductListPrice,
) -> ProductListPrice {
    ProductListPrice {
        currency_code: value.currency_code,
        amount: value.amount.normalize().to_string(),
        compare_at_amount: value
            .compare_at_amount
            .map(|compare_at| compare_at.normalize().to_string()),
        on_sale: value.on_sale,
    }
}
