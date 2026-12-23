use async_graphql::{Context, FieldError, InputObject, Result, SimpleObject};
use rustok_api::{RequestContext, TenantContext, graphql::GraphQLError};
use rustok_core::ModuleRuntimeExtensions;
use std::sync::Arc;

use crate::SearchAudienceRegistry;
use crate::storefront_product_catalog::{
    SharedStorefrontProductCatalogSearch, StorefrontProductCatalogQuery,
    StorefrontProductSearchUnavailable, normalize_catalog_query,
};

use super::types::{SearchFacetBucketPayload, SearchFacetGroupPayload};

#[derive(InputObject)]
pub struct StorefrontProductCatalogAxisInput {
    attribute_id: String,
    option_id: String,
}

#[derive(InputObject)]
pub struct StorefrontProductCatalogSearchInput {
    query: String,
    limit: Option<i32>,
    offset: Option<i32>,
    axis_values: Option<Vec<StorefrontProductCatalogAxisInput>>,
    facet_axes: Option<Vec<String>>,
    in_stock_only: Option<bool>,
}

#[derive(SimpleObject)]
pub struct StorefrontProductCatalogHit {
    id: String,
    title: String,
    url: String,
}

#[derive(SimpleObject)]
pub struct StorefrontProductCatalogSearchPayload {
    items: Vec<StorefrontProductCatalogHit>,
    total: u64,
    axis_facets: Vec<SearchFacetGroupPayload>,
}

impl StorefrontProductCatalogSearchInput {
    fn normalize(self) -> Result<StorefrontProductCatalogQuery> {
        normalize_catalog_query(
            self.query,
            self.limit,
            self.offset,
            self.axis_values
                .unwrap_or_default()
                .into_iter()
                .map(|axis| (axis.attribute_id, axis.option_id))
                .collect(),
            self.facet_axes.unwrap_or_default(),
            self.in_stock_only.unwrap_or(false),
        )
        .map_err(|error| <FieldError as GraphQLError>::bad_user_input(&error.to_string()))
    }
}

pub(super) async fn execute(
    ctx: &Context<'_>,
    input: StorefrontProductCatalogSearchInput,
) -> Result<StorefrontProductCatalogSearchPayload> {
    let unavailable = || {
        <FieldError as GraphQLError>::internal_error(
            &StorefrontProductSearchUnavailable.to_string(),
        )
    };
    let provider = ctx
        .data_opt::<Arc<ModuleRuntimeExtensions>>()
        .and_then(|extensions| extensions.get::<SharedStorefrontProductCatalogSearch>())
        .ok_or_else(unavailable)?;
    let tenant = ctx.data_opt::<TenantContext>().ok_or_else(unavailable)?;
    let request = ctx.data_opt::<RequestContext>().ok_or_else(unavailable)?;
    if request.tenant_id.is_nil() || request.tenant_id != tenant.id || !tenant.is_active {
        return Err(unavailable());
    }
    let registry = ctx
        .data_opt::<SearchAudienceRegistry>()
        .ok_or_else(unavailable)?;
    // A composed pilot must not fall back to a detached override lookup or
    // run five-second exact reads without the host's shared request quota.
    ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
        .ok_or_else(unavailable)?;
    ctx.data_opt::<crate::storefront_rate_limit::SearchRateLimiterHandle>()
        .ok_or_else(unavailable)?;
    super::enforce_public_search_rate_limit(ctx).await?;
    let input = input.normalize()?;
    rustok_api::graphql::require_modules_enabled(ctx, &["search", "commerce", "product"]).await?;
    let page = provider
        .search(registry, request, input)
        .await
        .map_err(|_| unavailable())?;
    Ok(StorefrontProductCatalogSearchPayload {
        total: page.total,
        items: page
            .items
            .into_iter()
            .map(|item| StorefrontProductCatalogHit {
                id: item.id.to_string(),
                title: item.title,
                url: item.url,
            })
            .collect(),
        axis_facets: page
            .axis_facets
            .into_iter()
            .map(|facet| SearchFacetGroupPayload {
                name: facet.name,
                buckets: facet
                    .buckets
                    .into_iter()
                    .map(|bucket| SearchFacetBucketPayload {
                        value: bucket.value,
                        label: bucket.label,
                        count: bucket.count,
                    })
                    .collect(),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_axis_selection_uses_bad_user_input() {
        let result = StorefrontProductCatalogSearchInput {
            query: "lamp".to_owned(),
            limit: None,
            offset: None,
            axis_values: Some(vec![StorefrontProductCatalogAxisInput {
                attribute_id: "not-an-axis-id".to_owned(),
                option_id: uuid::Uuid::from_u128(1).to_string(),
            }]),
            facet_axes: None,
            in_stock_only: None,
        }
        .normalize();
        let error = result.unwrap_err();
        assert_eq!(error.message, "Invalid catalog search input");
        assert_eq!(
            error
                .extensions
                .and_then(|extensions| extensions.get("code").cloned()),
            Some(async_graphql::Value::from("BAD_USER_INPUT"))
        );
    }
}
