//! Shared audience and response boundary for the opt-in Product Search pilot.
//! The GraphQL field calls through the host-selected provider. The native
//! storefront can call the same contract; this module does not install it.

use std::sync::Arc;

use rustok_api::RequestContext;
use rustok_search::storefront_product_catalog::{
    SharedStorefrontProductCatalogSearch, StorefrontProductCatalogQuery,
    StorefrontProductCatalogSearch,
};
use rustok_search::{
    SearchAudienceClass, SearchAudienceRegistry, SearchResult, canonical_search_result_url,
};
use rustok_search_ports::embedded::MAX_PRODUCT_AXIS_FACETS;

use super::{
    ChannelPort, NativeProductNamedSearchReadPort, PgSearchEngine, ProductChannelProjectionScope,
    ProductSearchPilotQuery, Uuid, search_pilot_product_catalog,
};

pub use rustok_search::storefront_product_catalog::{
    StorefrontProductSearchItem, StorefrontProductSearchPage, StorefrontProductSearchUnavailable,
};

/// Build the optional capability for one explicitly selected scope. A host
/// must install it in ModuleRuntimeExtensions; the default does not do so.
pub fn storefront_product_catalog_provider(
    engine: PgSearchEngine,
    catalog: Arc<NativeProductNamedSearchReadPort>,
    channel: ChannelPort,
    scope: ProductChannelProjectionScope,
) -> SharedStorefrontProductCatalogSearch {
    Arc::new(BoundStorefrontProductCatalog {
        engine,
        catalog,
        channel,
        scope,
    })
}

struct BoundStorefrontProductCatalog {
    engine: PgSearchEngine,
    catalog: Arc<NativeProductNamedSearchReadPort>,
    channel: ChannelPort,
    scope: ProductChannelProjectionScope,
}

#[async_trait::async_trait]
impl StorefrontProductCatalogSearch for BoundStorefrontProductCatalog {
    async fn search(
        &self,
        registry: &SearchAudienceRegistry,
        request: &RequestContext,
        query: StorefrontProductCatalogQuery,
    ) -> Result<StorefrontProductSearchPage, StorefrontProductSearchUnavailable> {
        search_storefront_product_pilot(
            &self.engine,
            self.catalog.clone(),
            self.channel.clone(),
            Some(registry),
            Some(&self.scope),
            request,
            ProductSearchPilotQuery {
                text: query.text,
                offset: query.offset,
                limit: query.limit,
                axis_pairs: query.axis_pairs,
                facet_axes: query.facet_axes,
                in_stock_only: query.in_stock_only,
                base_price: None,
            },
        )
        .await
    }
}

pub async fn search_storefront_product_pilot(
    engine: &PgSearchEngine,
    catalog: Arc<NativeProductNamedSearchReadPort>,
    channel: ChannelPort,
    registry: Option<&SearchAudienceRegistry>,
    enabled_scope: Option<&ProductChannelProjectionScope>,
    request: &RequestContext,
    input: ProductSearchPilotQuery,
) -> Result<StorefrontProductSearchPage, StorefrontProductSearchUnavailable> {
    require_public_commerce(registry)?;
    if input.facet_axes.len() > MAX_PRODUCT_AXIS_FACETS {
        return Err(StorefrontProductSearchUnavailable);
    }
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
        .map(|mut item| {
            if item.id.is_nil()
                || item.source_module != "commerce"
                || item.entity_type != "product"
                || item.locale.as_deref() != Some(locale)
            {
                return Err(StorefrontProductSearchUnavailable);
            }
            // Generic Search may read a route from module_record. A Product
            // link comes strictly from its verified type and identity.
            item.payload = serde_json::Value::Null;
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
    use rustok_search::engine::SearchFacetGroup;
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
                payload: serde_json::json!({
                    "variant_commerce": ["internal-fact"],
                    "channel_visibility": "internal-policy",
                    "module_record": {"route": format!("/en/modules/commerce?id={product}")}
                }),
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
