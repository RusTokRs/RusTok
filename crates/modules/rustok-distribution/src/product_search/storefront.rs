//! Shared audience and response boundary for the opt-in Product Search pilot.
//! GraphQL and the native storefront must use the same boundary; neither is
//! registered by this module.

use std::sync::Arc;

use rustok_api::RequestContext;
use rustok_search::{
    SearchAudienceClass, SearchAudienceRegistry, SearchResult, canonical_search_result_url,
    engine::SearchFacetGroup,
};
use serde::Serialize;

use super::{
    CatalogService, ChannelPort, PgSearchEngine, ProductChannelProjectionScope,
    ProductSearchPilotQuery, Uuid, search_pilot_product_catalog,
};

/// The shared wire-safe response excludes the stored document and arbitrary
/// facets. In particular it contains no SKU commerce facts or channel policy.
#[derive(Debug, Serialize)]
pub struct StorefrontProductSearchPage {
    pub items: Vec<StorefrontProductSearchItem>,
    pub total: u64,
    pub axis_facets: Vec<SearchFacetGroup>,
}

#[derive(Debug, Serialize)]
pub struct StorefrontProductSearchItem {
    pub id: Uuid,
    pub title: String,
    pub url: String,
}

/// No internal diagnostics or partially populated page crosses this boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Product search is temporarily unavailable")]
pub struct StorefrontProductSearchUnavailable;

pub async fn search_storefront_product_pilot(
    engine: &PgSearchEngine,
    catalog: Arc<CatalogService>,
    channel: ChannelPort,
    registry: Option<&SearchAudienceRegistry>,
    enabled_scope: Option<&ProductChannelProjectionScope>,
    request: &RequestContext,
    input: ProductSearchPilotQuery,
) -> Result<StorefrontProductSearchPage, StorefrontProductSearchUnavailable> {
    require_public_commerce(registry)?;
    let axis_facets = input.facet_axes.clone();
    let result =
        search_pilot_product_catalog(engine, catalog, channel, enabled_scope, request, input)
            .await
            .map_err(|error| {
                tracing::debug!(
                    error = %error,
                    correlation_id = %request.correlation_id,
                    "Storefront Product Search pilot did not produce an exact result"
                );
                StorefrontProductSearchUnavailable
            })?;
    storefront_page(result, &request.locale, &axis_facets)
}

fn require_public_commerce(
    registry: Option<&SearchAudienceRegistry>,
) -> Result<(), StorefrontProductSearchUnavailable> {
    // This pilot has no per-candidate audience gate. A gated Commerce
    // declaration cannot be replaced by discovery preflight or page filtering:
    // either would let unauthorized products influence totals and facets.
    match registry.and_then(|registry| registry.audience_class("commerce")) {
        Some(SearchAudienceClass::Public) => Ok(()),
        _ => Err(StorefrontProductSearchUnavailable),
    }
}

fn storefront_page(
    result: SearchResult,
    locale: &str,
    facet_axes: &[Uuid],
) -> Result<StorefrontProductSearchPage, StorefrontProductSearchUnavailable> {
    let items = result
        .items
        .into_iter()
        .map(|item| {
            if item.id.is_nil()
                || item.source_module != "commerce"
                || item.entity_type != "product"
                || item.locale.as_deref() != Some(locale)
            {
                return Err(StorefrontProductSearchUnavailable);
            }
            let url =
                canonical_search_result_url(&item).ok_or(StorefrontProductSearchUnavailable)?;
            Ok(StorefrontProductSearchItem {
                id: item.id,
                title: item.title,
                url,
            })
        })
        .collect::<Result<_, _>>()?;
    let axis_facets = result
        .facets
        .into_iter()
        .filter(|group| {
            group
                .name
                .strip_prefix("axis:")
                .and_then(|id| Uuid::parse_str(id).ok())
                .is_some_and(|id| facet_axes.contains(&id))
        })
        .collect();
    Ok(StorefrontProductSearchPage {
        items,
        total: result.total,
        axis_facets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use rustok_api::PortError;
    use rustok_search::{
        SearchAudiencePolicyPort, SearchAudienceRequest, SearchEngineKind, SearchRankingProfile,
        SearchResultItem,
    };

    struct GatedCommerce;
    #[async_trait]
    impl SearchAudiencePolicyPort for GatedCommerce {
        fn source_module(&self) -> &'static str {
            "commerce"
        }
        async fn public_discovery_allowed(&self, _: Uuid) -> Result<bool, PortError> {
            panic!("catalog-only pilot must not use discovery to bypass owner candidate checks");
        }
        async fn filter_eligible_candidates(
            &self,
            _: SearchAudienceRequest,
        ) -> Result<Vec<Uuid>, PortError> {
            panic!("catalog-only pilot does not implement gated exact counts");
        }
    }

    #[test]
    fn pilot_requires_the_shared_registry_to_declare_commerce_public() {
        assert!(require_public_commerce(None).is_err());
        let mut registry = SearchAudienceRegistry::new();
        registry.declare_public("blog").unwrap();
        assert!(require_public_commerce(Some(&registry)).is_err());
        let mut public = registry.clone();
        public.declare_public("commerce").unwrap();
        assert!(require_public_commerce(Some(&public)).is_ok());
        registry.register(GatedCommerce).unwrap();
        assert!(require_public_commerce(Some(&registry)).is_err());
    }

    #[test]
    fn page_only_carries_public_product_identity_and_requested_axis_facets() {
        let product = Uuid::from_u128(1);
        let axis = Uuid::from_u128(2);
        let other_axis = Uuid::from_u128(3);
        let fixture = SearchResult {
            items: vec![SearchResultItem {
                id: product,
                locale: Some("en".into()),
                entity_type: "product".into(),
                source_module: "commerce".into(),
                title: "Lamp".into(),
                snippet: Some("private snippet".into()),
                score: 1.0,
                payload: serde_json::json!({"variant_commerce":["internal-fact"],"channel_visibility":"internal-policy"}),
            }],
            total: 1,
            took_ms: 1,
            engine: SearchEngineKind::Postgres,
            ranking_profile: SearchRankingProfile::Catalog,
            facets: [
                format!("axis:{axis}"),
                format!("axis:{other_axis}"),
                "has_price".into(),
            ]
            .into_iter()
            .map(|name| SearchFacetGroup {
                name,
                buckets: vec![],
            })
            .collect(),
        };
        let result = storefront_page(fixture.clone(), "en", &[axis]).unwrap();
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            serde_json::json!({
                "items": [{"id": product, "title": "Lamp", "url": format!("/store/products/{product}")}],
                "total": 1, "axis_facets": [{"name": format!("axis:{axis}"), "buckets": []}]
            })
        );
        assert!(storefront_page(fixture.clone(), "fr", &[axis]).is_err());
        let mut mixed = fixture;
        mixed.items.push(SearchResultItem {
            source_module: "blog".into(),
            ..mixed.items[0].clone()
        });
        assert!(storefront_page(mixed, "en", &[axis]).is_err());
    }
}
