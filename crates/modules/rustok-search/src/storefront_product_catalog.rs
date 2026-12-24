//! Search-owned contract for the opt-in, exact Product-only operation.
//! The default runtime contains no provider. This is not the mixed-source
//! SearchQueryPort and must never fall back to it.

use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{
    HostRuntimeContext, RequestContext, TenantContext,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_search_ports::embedded::MAX_PRODUCT_AXIS_FACETS;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{SearchAudienceRegistry, engine::SearchFacetGroup};

#[derive(Debug)]
pub struct StorefrontProductCatalogQuery {
    pub text: String,
    pub offset: usize,
    pub limit: usize,
    pub axis_pairs: Vec<(Uuid, Uuid)>,
    pub facet_axes: Vec<Uuid>,
    pub in_stock_only: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StorefrontProductSearchPage {
    pub items: Vec<StorefrontProductSearchItem>,
    pub total: u64,
    pub axis_facets: Vec<SearchFacetGroup>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StorefrontProductSearchItem {
    pub id: Uuid,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorefrontProductSearchUnavailable;

impl std::fmt::Display for StorefrontProductSearchUnavailable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Product search is temporarily unavailable")
    }
}

impl std::error::Error for StorefrontProductSearchUnavailable {}

#[async_trait]
pub trait StorefrontProductCatalogSearch: Send + Sync {
    /// The request and registry must come from the trusted host. Transport
    /// owns effective Search availability and rate limiting before dispatch.
    async fn search(
        &self,
        registry: &SearchAudienceRegistry,
        request: &RequestContext,
        query: StorefrontProductCatalogQuery,
    ) -> Result<StorefrontProductSearchPage, StorefrontProductSearchUnavailable>;
}

pub type SharedStorefrontProductCatalogSearch = Arc<dyn StorefrontProductCatalogSearch>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidStorefrontProductCatalogQuery;

impl std::fmt::Display for InvalidStorefrontProductCatalogQuery {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Invalid catalog search input")
    }
}

impl std::error::Error for InvalidStorefrontProductCatalogQuery {}

/// Shared input limits. Request scope is not part of the wire input.
pub fn normalize_catalog_query(
    text: String,
    limit: Option<i32>,
    offset: Option<i32>,
    axis_values: Vec<(String, String)>,
    facet_axes: Vec<String>,
    in_stock_only: bool,
) -> Result<StorefrontProductCatalogQuery, InvalidStorefrontProductCatalogQuery> {
    let text = text.trim();
    let limit = limit.unwrap_or(12);
    let offset = offset.unwrap_or(0);
    if text.is_empty()
        || text.len() > 256
        || !(1..=50).contains(&limit)
        || !(0..=10_000).contains(&offset)
        || axis_values.len() > 160
        || facet_axes.len() > MAX_PRODUCT_AXIS_FACETS
    {
        return Err(InvalidStorefrontProductCatalogQuery);
    }
    let parse_id = |value: String| {
        Uuid::parse_str(&value)
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or(InvalidStorefrontProductCatalogQuery)
    };
    Ok(StorefrontProductCatalogQuery {
        text: text.to_owned(),
        limit: limit as usize,
        offset: offset as usize,
        axis_pairs: axis_values
            .into_iter()
            .map(|(attribute, option)| Ok((parse_id(attribute)?, parse_id(option)?)))
            .collect::<Result<_, _>>()?,
        facet_axes: facet_axes
            .into_iter()
            .map(parse_id)
            .collect::<Result<_, _>>()?,
        in_stock_only,
    })
}

/// Native host entry. Provider, audience, availability and quota are mandatory.
/// IP must come from the HTTP host's trust middleware, not client input.
pub async fn execute_native_catalog_search(
    host: &HostRuntimeContext,
    tenant: &TenantContext,
    request: &RequestContext,
    trusted_ip: Option<&str>,
    query: StorefrontProductCatalogQuery,
) -> Result<StorefrontProductSearchPage, StorefrontProductSearchUnavailable> {
    use crate::storefront_rate_limit::{
        STOREFRONT_SEARCH_SURFACE, SearchRateLimiterHandle, storefront_rate_limit_key,
    };

    if request.tenant_id.is_nil() || request.tenant_id != tenant.id || !tenant.is_active {
        return Err(StorefrontProductSearchUnavailable);
    }
    let provider = host
        .shared_get::<SharedStorefrontProductCatalogSearch>()
        .ok_or(StorefrontProductSearchUnavailable)?;
    let policy = host
        .shared_get::<SharedModuleEffectivePolicyReader>()
        .ok_or(StorefrontProductSearchUnavailable)?;
    let registry = host
        .shared_get::<SearchAudienceRegistry>()
        .ok_or(StorefrontProductSearchUnavailable)?;
    let quota = host
        .shared_get::<SearchRateLimiterHandle>()
        .ok_or(StorefrontProductSearchUnavailable)?;
    let key = storefront_rate_limit_key(
        tenant.id,
        request.user_id,
        trusted_ip,
        STOREFRONT_SEARCH_SURFACE,
    );
    quota
        .0
        .check_rate_limit(&key)
        .await
        .map_err(|_| StorefrontProductSearchUnavailable)?;
    let policy = policy
        .0
        .resolve(tenant.id)
        .await
        .map_err(|_| StorefrontProductSearchUnavailable)?;
    if !["search", "commerce", "product"].iter().all(|slug| {
        policy
            .decisions
            .iter()
            .any(|value| value.module_slug == *slug && value.enabled)
    }) {
        return Err(StorefrontProductSearchUnavailable);
    }
    provider.search(&registry, request, query).await
}
