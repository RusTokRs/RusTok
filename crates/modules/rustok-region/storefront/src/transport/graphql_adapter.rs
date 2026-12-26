use rustok_graphql::{GraphqlRequest, execute as execute_graphql, graphql_url};
use serde::{Deserialize, Serialize};

use crate::core::resolve_storefront_regions;
use crate::model::{StorefrontRegion, StorefrontRegionsData};

use super::ApiError;

const STOREFRONT_REGIONS_QUERY: &str = "query StorefrontRegions($locale: String) { storefrontRegions(locale: $locale) { id name currencyCode taxProviderId taxRate taxIncluded countryTaxPolicies { countryCode taxRate taxIncluded } countries } }";

#[derive(Debug, Deserialize)]
struct StorefrontRegionsResponse {
    #[serde(rename = "storefrontRegions")]
    storefront_regions: Vec<StorefrontRegion>,
}

#[derive(Debug, Serialize)]
struct StorefrontRegionsVariables {
    locale: Option<String>,
}

async fn request<V, T>(query: &str, variables: Option<V>) -> Result<T, ApiError>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(query, variables),
        None,
        rustok_graphql::configured_tenant_slug(),
        None,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn fetch_regions(
    selected_region_id: Option<String>,
    locale: Option<String>,
) -> Result<StorefrontRegionsData, ApiError> {
    fetch_storefront_regions_graphql(selected_region_id, locale).await
}

async fn fetch_storefront_regions_graphql(
    selected_region_id: Option<String>,
    locale: Option<String>,
) -> Result<StorefrontRegionsData, ApiError> {
    let response: StorefrontRegionsResponse = request(
        STOREFRONT_REGIONS_QUERY,
        Some(StorefrontRegionsVariables { locale }),
    )
    .await?;
    Ok(resolve_storefront_regions(
        response.storefront_regions,
        selected_region_id,
    ))
}
