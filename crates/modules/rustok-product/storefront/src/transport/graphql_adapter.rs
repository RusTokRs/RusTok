#![allow(clippy::too_many_arguments)]

use super::native_server_adapter::ApiError;
use crate::catalog_controls::CatalogListInput;
use crate::model::{
    ProductCatalogCategoryOption, ProductCatalogFacet, ProductCatalogSearchOption,
    ProductCatalogSearchOptions, ProductDetail, ProductList, ProductPricingDetail,
};
use rustok_graphql::{GraphqlRequest, execute as execute_graphql, graphql_url};
use serde::{Deserialize, Serialize};

const STOREFRONT_PRODUCTS_QUERY: &str = "query StorefrontProductCatalog($locale: String, $filter: StorefrontProductCatalogFilter) { storefrontProductCatalog(locale: $locale, filter: $filter) { total page perPage hasNext priceFilterAvailable items { id status title handle sellerId vendor productType tags primaryImage { mediaId url altText position } priceFrom { currencyCode amount compareAtAmount onSale } createdAt publishedAt } } }";
const STOREFRONT_PRODUCT_QUERY: &str = "query StorefrontCommerceProduct($locale: String, $id: UUID, $handle: String, $includePrimaryBrand: Boolean!) { storefrontProduct(locale: $locale, id: $id, handle: $handle) { id status primaryCategoryId sellerId vendor productType tags catalogTags { id name } publishedAt brands { brandId isPrimary } primaryBrand @include(if: $includePrimaryBrand) { id name } images { id mediaId url altText position } translations { locale title handle description } variantAxes { id attributeId name position allowedValues { optionId value position } } variants { id imageId title sku inventoryQuantity inventoryPolicy combinationIdentity axisValues { attributeId optionId } inStock prices { currencyCode amount compareAtAmount onSale } } attributes { code label valueType isLocalized values { text } } } }";
const STOREFRONT_SAME_BRAND_QUERY: &str = "query StorefrontSameBrand($locale: String, $filter: StorefrontProductCatalogFilter, $brandId: UUID!) { storefrontProductCatalog(locale: $locale, filter: $filter, brandId: $brandId) { items { id title status publishedAt primaryImage { mediaId url altText } } } }";
const STOREFRONT_RECOMMENDATIONS_QUERY: &str = "query StorefrontProductRecommendations($productId: UUID!, $locale: String, $currencyCode: String) { storefrontProductRecommendations(productId: $productId, locale: $locale, currencyCode: $currencyCode) { related { ...RecommendationCard } accessories { ...RecommendationCard } } } fragment RecommendationCard on GqlStorefrontRelatedProduct { id title handle image { mediaId url altText position } priceFrom { currencyCode amount compareAtAmount onSale } }";
const STOREFRONT_PRICING_PRODUCT_QUERY: &str = "query StorefrontProductPricing($locale: String, $id: UUID!, $currencyCode: String, $regionId: UUID, $priceListId: UUID, $channelId: UUID, $channelSlug: String, $quantity: Int) { storefrontPricingProduct(locale: $locale, id: $id, currencyCode: $currencyCode, regionId: $regionId, priceListId: $priceListId, channelId: $channelId, channelSlug: $channelSlug, quantity: $quantity) { resolutionContext { currencyCode regionId priceListId channelId channelSlug quantity } resolvedAt id variants { id title sku effectivePrice { source { priceId kind ruleKind adjustmentPercent } currencyCode amount compareAtAmount discountPercent onSale priceListId channelId channelSlug } } } }";
const STOREFRONT_CATALOG_SEARCH_OPTIONS_QUERY: &str = "query StorefrontCatalogSearchOptions($locale: String!) { storefrontCatalogSearchOptions(locale: $locale) { categoryOptions { value label name parentId } attributeOptions { value label } } }";
const STOREFRONT_SHOP_CATEGORIES_QUERY: &str = "query StorefrontShopCategories($locale: String!) { storefrontCatalogSearchOptions(locale: $locale, shopPreview: true) { categoryOptions { value label name parentId imageUrl } } }";
const STOREFRONT_CATALOG_FACETS_QUERY: &str = "query StorefrontCatalogFacets($locale: String, $filter: StorefrontProductCatalogFilter, $facetCodes: [String!]!) { storefrontProductCatalogFacets(locale: $locale, filter: $filter, facetCodes: $facetCodes) { code label valueType isLocalized isEnumerable isTruncated totalProducts values { value label count } } }";

impl From<rustok_graphql::GraphqlHttpError> for ApiError {
    fn from(value: rustok_graphql::GraphqlHttpError) -> Self {
        Self::Graphql(value.to_string())
    }
}

#[derive(Debug, Deserialize)]
struct StorefrontProductsResponse {
    #[serde(rename = "storefrontProductCatalog")]
    storefront_product_catalog: ProductList,
}

#[derive(Debug, Deserialize)]
struct StorefrontProductResponse {
    // GraphQL must include the requested field, even when the product is absent.
    #[serde(
        rename = "storefrontProduct",
        deserialize_with = "Deserialize::deserialize"
    )]
    storefront_product: Option<GraphqlProductWithBrand>,
}

#[derive(Debug, Deserialize)]
struct GraphqlProductWithBrand {
    #[serde(flatten)]
    detail: ProductDetail,
    #[serde(default)]
    brands: Vec<GraphqlProductBrandLink>,
    // This optional summary cannot cause the main Product to disappear if its
    // payload is omitted or malformed.
    #[serde(rename = "primaryBrand", default)]
    primary_brand: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct GraphqlPrimaryBrand {
    id: uuid::Uuid,
    name: String,
}

fn verified_graphql_brand_name(
    primary_id: Option<uuid::Uuid>,
    payload: Option<serde_json::Value>,
) -> Option<String> {
    let brand: GraphqlPrimaryBrand = serde_json::from_value(payload?).ok()?;
    crate::core::verified_primary_brand_name(primary_id?, brand.id, &brand.name)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphqlProductBrandLink {
    brand_id: String,
    is_primary: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SameBrandResponse {
    storefront_product_catalog: SameBrandPage,
}

#[derive(Debug, Deserialize)]
struct SameBrandPage {
    items: Vec<SameBrandRow>,
}

#[derive(Debug, Deserialize)]
struct SameBrandRow {
    #[serde(flatten)]
    card: crate::model::SameBrandCard,
    status: String,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StorefrontRecommendationsResponse {
    #[serde(rename = "storefrontProductRecommendations")]
    products: rustok_product_relations_storefront::ProductRecommendations,
}

#[derive(Debug, Serialize)]
struct StorefrontRecommendationsVariables {
    #[serde(rename = "productId")]
    product_id: uuid::Uuid,
    locale: Option<String>,
    #[serde(rename = "currencyCode", skip_serializing_if = "Option::is_none")]
    currency_code: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StorefrontPricingProductResponse {
    #[serde(rename = "storefrontPricingProduct")]
    storefront_pricing_product: Option<ProductPricingDetail>,
}

#[derive(Debug, Serialize)]
struct StorefrontProductsVariables {
    locale: Option<String>,
    filter: StorefrontProductsFilter,
}

#[derive(Debug, Serialize)]
struct StorefrontProductVariables {
    locale: Option<String>,
    id: Option<uuid::Uuid>,
    handle: Option<String>,
    #[serde(rename = "includePrimaryBrand")]
    include_primary_brand: bool,
}

#[derive(Debug, Serialize)]
struct StorefrontPricingProductVariables {
    locale: Option<String>,
    id: String,
    #[serde(rename = "currencyCode")]
    currency_code: Option<String>,
    #[serde(rename = "regionId")]
    region_id: Option<String>,
    #[serde(rename = "priceListId")]
    price_list_id: Option<String>,
    #[serde(rename = "channelId")]
    channel_id: Option<String>,
    #[serde(rename = "channelSlug")]
    channel_slug: Option<String>,
    quantity: Option<i32>,
}

#[derive(Debug, Serialize)]
struct StorefrontProductsFilter {
    search: Option<String>,
    #[serde(rename = "categoryId")]
    category_id: Option<String>,
    #[serde(rename = "tagId", skip_serializing_if = "Option::is_none")]
    tag_id: Option<uuid::Uuid>,
    #[serde(rename = "brandId", skip_serializing_if = "Option::is_none")]
    brand_id: Option<uuid::Uuid>,
    #[serde(rename = "sortBy")]
    sort_by: Option<String>,
    #[serde(rename = "sortDirection")]
    sort_direction: Option<String>,
    #[serde(rename = "attributeFilters")]
    attribute_filters: Vec<String>,
    /// Display currency of the catalog-card price snapshot.
    #[serde(rename = "currencyCode")]
    currency_code: Option<String>,
    #[serde(rename = "minPrice", skip_serializing_if = "Option::is_none")]
    min_price: Option<String>,
    #[serde(rename = "maxPrice", skip_serializing_if = "Option::is_none")]
    max_price: Option<String>,
    #[serde(rename = "probePriceFilter", skip_serializing_if = "Option::is_none")]
    probe_price_filter: Option<bool>,
    page: Option<u64>,
    #[serde(rename = "perPage")]
    per_page: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct StorefrontCatalogFacetsResponse {
    #[serde(rename = "storefrontProductCatalogFacets")]
    facets: Vec<ProductCatalogFacet>,
}

#[derive(Debug, Serialize)]
struct StorefrontCatalogFacetsVariables {
    locale: Option<String>,
    filter: StorefrontProductsFilter,
    #[serde(rename = "facetCodes")]
    facet_codes: Vec<String>,
}

#[derive(Serialize)]
struct CatalogSearchOptionsVariables {
    locale: String,
}

#[derive(Deserialize)]
struct CatalogSearchOptionsResponse {
    #[serde(rename = "storefrontCatalogSearchOptions")]
    options: GraphqlCatalogSearchOptions,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphqlCatalogSearchOptions {
    category_options: Vec<ProductCatalogCategoryOption>,
    attribute_options: Vec<ProductCatalogSearchOption>,
}

async fn request<V, T>(query: &str, variables: V) -> Result<T, ApiError>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(query, Some(variables)),
        rustok_auth_ui::ui::leptos::storage::get_token(),
        rustok_auth_ui::ui::leptos::storage::get_tenant(),
        None,
    )
    .await
    .map_err(ApiError::from)
}

pub async fn fetch_catalog_search_options(
    locale: String,
) -> Result<ProductCatalogSearchOptions, ApiError> {
    let response: CatalogSearchOptionsResponse = request(
        STOREFRONT_CATALOG_SEARCH_OPTIONS_QUERY,
        CatalogSearchOptionsVariables { locale },
    )
    .await?;
    Ok(ProductCatalogSearchOptions {
        category_options: response.options.category_options,
        attribute_options: response.options.attribute_options,
    })
}

pub(super) async fn fetch_shop_categories(
    locale: String,
) -> Result<Vec<ProductCatalogCategoryOption>, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Categories {
        category_options: Vec<ProductCatalogCategoryOption>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        storefront_catalog_search_options: Categories,
    }

    let response: Response = request(
        STOREFRONT_SHOP_CATEGORIES_QUERY,
        CatalogSearchOptionsVariables { locale },
    )
    .await?;
    Ok(response.storefront_catalog_search_options.category_options)
}

/// Facet counting shares the catalog filter set but never paginates: buckets are aggregated over
/// every matching product.
fn catalog_facets_filter(controls: &CatalogListInput) -> StorefrontProductsFilter {
    StorefrontProductsFilter {
        search: controls.search.clone(),
        category_id: controls.category_id.clone(),
        tag_id: controls.tag_id,
        brand_id: controls.brand_id,
        sort_by: controls.sort_by.clone(),
        sort_direction: controls.sort_direction.clone(),
        attribute_filters: controls.attribute_filters.clone(),
        currency_code: controls.currency_code.clone(),
        min_price: controls.min_price.clone(),
        max_price: controls.max_price.clone(),
        probe_price_filter: None,
        page: None,
        per_page: None,
    }
}

pub(super) async fn fetch_catalog_brands(
    locale: Option<String>,
    search: Option<String>,
) -> Result<Option<crate::model::CatalogBrandDirectory>, ApiError> {
    #[derive(Serialize)]
    struct Variables {
        locale: Option<String>,
        search: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        storefront_catalog_brands: Option<crate::model::CatalogBrandDirectory>,
    }

    let response: Response = request(
        "query StorefrontCatalogBrands($locale: String, $search: String) { storefrontCatalogBrands(locale: $locale, search: $search) { entries { id name } hasMore } }",
        Variables { locale, search },
    ).await?;
    Ok(response.storefront_catalog_brands)
}

pub async fn fetch_catalog_facets(
    locale: Option<String>,
    controls: CatalogListInput,
    facet_codes: Vec<String>,
) -> Result<Vec<ProductCatalogFacet>, ApiError> {
    let response: StorefrontCatalogFacetsResponse = request(
        STOREFRONT_CATALOG_FACETS_QUERY,
        StorefrontCatalogFacetsVariables {
            locale,
            filter: catalog_facets_filter(&controls),
            facet_codes,
        },
    )
    .await?;
    Ok(response.facets)
}

pub(super) async fn fetch_products(
    locale: Option<String>,
    controls: CatalogListInput,
    page: u64,
    per_page: u64,
) -> Result<ProductList, ApiError> {
    let products_response: StorefrontProductsResponse = request(
        STOREFRONT_PRODUCTS_QUERY,
        StorefrontProductsVariables {
            locale,
            filter: StorefrontProductsFilter {
                search: controls.search,
                category_id: controls.category_id,
                tag_id: controls.tag_id,
                brand_id: controls.brand_id,
                sort_by: controls.sort_by,
                sort_direction: controls.sort_direction,
                attribute_filters: controls.attribute_filters,
                currency_code: controls.currency_code,
                min_price: controls.min_price,
                max_price: controls.max_price,
                probe_price_filter: controls.probe_price_filter.then_some(true),
                page: Some(page),
                per_page: Some(per_page),
            },
        },
    )
    .await?;

    Ok(products_response.storefront_product_catalog)
}

pub(super) async fn fetch_product_detail(
    id: Option<uuid::Uuid>,
    handle: Option<String>,
    locale: Option<String>,
    currency_code: Option<String>,
    omit_same_brand: bool,
    include_primary_brand: bool,
) -> Result<Option<ProductDetail>, ApiError> {
    let response: StorefrontProductResponse = request(
        STOREFRONT_PRODUCT_QUERY,
        StorefrontProductVariables {
            locale: locale.clone(),
            id,
            handle,
            include_primary_brand,
        },
    )
    .await?;
    let Some(GraphqlProductWithBrand {
        detail: mut product,
        brands,
        primary_brand,
    }) = response.storefront_product
    else {
        return Ok(None);
    };
    // Only the independently admitted public summary can supply this field.
    product.primary_brand_name = None;
    product.primary_brand_id = None;
    if let Ok(product_id) = uuid::Uuid::parse_str(&product.id)
        && !product_id.is_nil()
        && id.is_none_or(|expected| expected == product_id)
    {
        let primary_id = crate::core::sole_primary_brand(
            brands
                .into_iter()
                .map(|link| (link.is_primary, uuid::Uuid::parse_str(&link.brand_id).ok())),
        );
        if include_primary_brand {
            product.primary_brand_name = verified_graphql_brand_name(primary_id, primary_brand);
            product.primary_brand_id = primary_id.filter(|_| product.primary_brand_name.is_some());
        }
        let brand_id = primary_id.filter(|_| !omit_same_brand);
        let recommendations_locale = locale.clone();
        let recommendations_currency = currency_code.clone();
        let recommendations = async move {
            request::<_, StorefrontRecommendationsResponse>(
                STOREFRONT_RECOMMENDATIONS_QUERY,
                StorefrontRecommendationsVariables {
                    product_id,
                    locale: recommendations_locale,
                    currency_code: recommendations_currency,
                },
            )
            .await
        };
        // Both optional reads fail independently. Work is bounded to the
        // current Product and one page from the guarded public catalog.
        let same_brand = async move {
            let Some(brand_id) = brand_id else {
                return Vec::new();
            };
            let result = request::<_, SameBrandResponse>(
                STOREFRONT_SAME_BRAND_QUERY,
                serde_json::json!({
                    "locale": locale,
                    "brandId": brand_id,
                    "filter": { "page": 1, "perPage": crate::core::SAME_BRAND_PAGE_SIZE }
                }),
            )
            .await;
            let Ok(result) = result else {
                return Vec::new();
            };
            crate::core::same_brand_cards(
                product_id,
                result
                    .storefront_product_catalog
                    .items
                    .into_iter()
                    .take(crate::core::SAME_BRAND_PAGE_SIZE as usize)
                    .filter(|row| {
                        row.status.eq_ignore_ascii_case("active")
                            && row
                                .published_at
                                .as_deref()
                                .is_some_and(|date| !date.trim().is_empty())
                    })
                    .map(|row| row.card),
            )
        };
        let (related, same_brand) = futures_util::future::join(recommendations, same_brand).await;
        product.same_brand = same_brand;
        if let Ok(mut related) = related {
            for card in related
                .products
                .related
                .iter_mut()
                .chain(&mut related.products.accessories)
            {
                card.price_from = card
                    .price_from
                    .take()
                    .filter(|price| currency_code.as_deref() == Some(price.currency_code.as_str()));
            }
            product.related_products = related.products.related;
            product.accessories = related.products.accessories;
        }
    }
    Ok(Some(product))
}

pub(super) async fn fetch_buyer_quote(
    input: crate::core::buyer::BuyerQuoteRequest,
) -> Result<ProductPricingDetail, ApiError> {
    crate::core::buyer::validate_quote_request(&input)
        .map_err(|_| ApiError::Graphql("Invalid buyer quote request".into()))?;
    let pricing = input.pricing;
    let response: StorefrontPricingProductResponse = request(
        STOREFRONT_PRICING_PRODUCT_QUERY,
        StorefrontPricingProductVariables {
            locale: input.locale,
            id: input.product_id,
            currency_code: Some(pricing.currency_code),
            region_id: pricing.region_id,
            price_list_id: pricing.price_list_id,
            channel_id: pricing.channel_id,
            channel_slug: pricing.channel_slug,
            quantity: Some(pricing.quantity),
        },
    )
    .await?;
    response
        .storefront_pricing_product
        .ok_or_else(|| ApiError::Graphql("The selected product quote is not available".into()))
}

#[cfg(test)]
mod tests {
    use super::{CatalogSearchOptionsResponse, StorefrontProductResponse};

    #[test]
    fn missing_product_field_is_a_decode_error_not_an_authoritative_miss() {
        assert!(serde_json::from_str::<StorefrontProductResponse>(r#"{}"#).is_err());
        let response =
            serde_json::from_str::<StorefrontProductResponse>(r#"{"storefrontProduct":null}"#)
                .expect("explicit null is a valid storefront Product response");
        assert!(response.storefront_product.is_none());
    }

    #[test]
    fn search_option_projection_reads_graphql_camel_case() {
        let response = serde_json::from_str::<CatalogSearchOptionsResponse>(
            r#"{"storefrontCatalogSearchOptions":{
                "categoryOptions":[{"value":"category","label":"Category path","name":"Category","parentId":"00000000-0000-0000-0000-000000000001"}],
                "attributeOptions":[{"value":"color","label":"Color"}]
            }}"#,
        )
        .expect("Commerce search option envelope should decode");
        assert_eq!(response.options.category_options[0].value, "category");
        assert_eq!(
            response.options.category_options[0].parent_id.as_deref(),
            Some("00000000-0000-0000-0000-000000000001")
        );
        assert_eq!(response.options.attribute_options[0].value, "color");
        assert!(
            serde_json::from_str::<CatalogSearchOptionsResponse>(
                r#"{"storefrontCatalogSearchOptions":{"categoryOptions":[]}}"#
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod primary_brand_tests {
    use super::*;

    #[test]
    fn primary_brand_requires_exact_non_nil_admitted_identity_and_trimmed_name() {
        let id = uuid::Uuid::from_u128(1);
        assert_eq!(
            verified_graphql_brand_name(
                Some(id),
                Some(serde_json::json!({
                    "id": id, "name": "  Verified Brand  "
                }))
            )
            .as_deref(),
            Some("Verified Brand")
        );
        for value in [
            serde_json::json!({"id": id, "name": ""}),
            serde_json::json!({"id": uuid::Uuid::from_u128(2), "name": "Wrong Brand"}),
            serde_json::json!({"id": uuid::Uuid::nil(), "name": "Nil Brand"}),
            serde_json::json!({"id": id, "name": 42}),
            serde_json::json!(null),
        ] {
            assert_eq!(verified_graphql_brand_name(Some(id), Some(value)), None);
        }
        assert_eq!(
            verified_graphql_brand_name(
                None,
                Some(serde_json::json!({
                    "id": id, "name": "No sole primary link"
                }))
            ),
            None
        );
    }
}
