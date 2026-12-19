#![cfg(feature = "ssr")]

use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
    routing::post,
};
use leptos::prelude::provide_context;
use rustok_api::{
    ChannelContext, HostRuntimeContext, ModuleEffectivePolicyDecisionView,
    ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView, RequestContext,
    ResolvedRequestLocale, TenantContext,
    context::{ChannelContextExtension, ChannelResolutionSource, TenantContextExtension},
    module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_search::{
    SearchAudienceRegistry,
    storefront_product_catalog::{
        SharedStorefrontProductCatalogSearch, StorefrontProductCatalogQuery,
        StorefrontProductCatalogSearch, StorefrontProductSearchItem, StorefrontProductSearchPage,
        StorefrontProductSearchUnavailable,
    },
    storefront_rate_limit::{
        SearchRateLimitError, SearchRateLimitExceeded, SearchRateLimiter, SearchRateLimiterHandle,
        TRUSTED_CLIENT_IP_HEADER,
    },
};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

const TENANT: Uuid = Uuid::from_u128(1);
const CHANNEL: Uuid = Uuid::from_u128(2);
const PRODUCT: Uuid = Uuid::from_u128(3);
const PATH: &str = "/api/fn/search/storefront-product-catalog";

struct Probe;

#[async_trait::async_trait]
impl StorefrontProductCatalogSearch for Probe {
    async fn search(
        &self,
        _: &SearchAudienceRegistry,
        request: &RequestContext,
        query: StorefrontProductCatalogQuery,
    ) -> Result<StorefrontProductSearchPage, StorefrontProductSearchUnavailable> {
        assert_eq!(request.tenant_id, TENANT);
        assert_eq!(request.channel_id, Some(CHANNEL));
        assert_eq!(request.locale, "en");
        match query.text.as_str() {
            "lamp" => Ok(StorefrontProductSearchPage {
                items: vec![StorefrontProductSearchItem {
                    id: PRODUCT,
                    title: "Lamp".into(),
                    url: format!("/store/products/{PRODUCT}"),
                }],
                total: 1,
                axis_facets: vec![],
            }),
            "empty" => Ok(StorefrontProductSearchPage {
                items: vec![],
                total: 0,
                axis_facets: vec![],
            }),
            _ => Err(StorefrontProductSearchUnavailable),
        }
    }
}

struct Policy(bool);

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for Policy {
    async fn resolve(
        &self,
        tenant_id: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        assert_eq!(tenant_id, TENANT);
        Ok(ModuleEffectivePolicyView {
            policy_revision: "pilot".into(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "search".into(),
                enabled: self.0,
                selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                policy_revision: "pilot".into(),
                denial_reasons: vec![],
            }],
        })
    }
}

struct Quota(bool);

#[async_trait::async_trait]
impl SearchRateLimiter for Quota {
    fn namespace(&self) -> &str {
        "native-test"
    }

    async fn check_rate_limit(&self, key: &str) -> Result<(), SearchRateLimitError> {
        assert_eq!(
            key,
            format!("tenant:{TENANT}:storefront_search:ip:203.0.113.7")
        );
        if self.0 {
            Ok(())
        } else {
            Err(SearchRateLimitError::Exceeded(SearchRateLimitExceeded {
                limit: 1,
                retry_after: 10,
            }))
        }
    }
}

fn app(installed: bool, enabled: bool, quota: Option<bool>) -> Router {
    let host = HostRuntimeContext::new(Default::default())
        .with_shared_value(SearchAudienceRegistry::new())
        .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Policy(enabled))));
    let host = if installed {
        host.with_shared_value(Arc::new(Probe) as SharedStorefrontProductCatalogSearch)
    } else {
        host
    };
    let host = if let Some(allow) = quota {
        host.with_shared_value(SearchRateLimiterHandle(Arc::new(Quota(allow))))
    } else {
        host
    };
    Router::new().route(
        PATH,
        post(move |request| {
            let host = host.clone();
            async move {
                leptos_axum::handle_server_fns_with_context(
                    move || provide_context(host.clone()),
                    request,
                )
                .await
            }
        }),
    )
}

fn request(query: &str) -> Request<Body> {
    let mut request = Request::post(PATH)
        .header("content-type", "application/json")
        .header("accept", "application/json")
        // Simulate the host's sanitized value; the forwarded header is ignored.
        .header(TRUSTED_CLIENT_IP_HEADER, "203.0.113.7")
        .header("x-forwarded-for", "198.51.100.8")
        .body(Body::from(json!({"input": {"query": query, "axisValues":[], "facetAxes":[], "inStockOnly":false}}).to_string()))
        .unwrap();
    request
        .extensions_mut()
        .insert(TenantContextExtension(TenantContext {
            id: TENANT,
            name: "Test".into(),
            slug: "test".into(),
            domain: None,
            settings: json!({}),
            default_locale: "en".into(),
            is_active: true,
        }));
    request
        .extensions_mut()
        .insert(ChannelContextExtension(ChannelContext {
            id: CHANNEL,
            tenant_id: TENANT,
            slug: "beta".into(),
            name: "Beta".into(),
            is_active: true,
            status: "active".into(),
            target_type: None,
            target_value: None,
            settings: json!({}),
            resolution_source: ChannelResolutionSource::Default,
            resolution_trace: vec![],
        }));
    request.extensions_mut().insert(ResolvedRequestLocale {
        requested_locale: None,
        effective_locale: "en".into(),
    });
    request
}

#[tokio::test]
async fn mounted_catalog_server_function_uses_host_policy_and_shared_quota() {
    // Link the real module and its inventory-registered server function.
    use rustok_search_storefront::transport::native_server_adapter::storefront_product_catalog_native;
    let _linked = storefront_product_catalog_native;
    let enabled = app(true, true, Some(true));
    for (query, expected) in [("lamp", 1), ("empty", 0)] {
        let response = enabled.clone().oneshot(request(query)).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        assert!(
            status.is_success(),
            "{status}: {}",
            String::from_utf8_lossy(&bytes)
        );
        let data: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(data["total"], expected);
        if expected == 1 {
            assert_eq!(data["items"][0]["title"], "Lamp");
        }
    }
    for (app, query) in [
        (app(false, true, Some(true)), "lamp"),
        (app(true, false, Some(true)), "lamp"),
        (app(true, true, None), "lamp"),
        (app(true, true, Some(false)), "lamp"),
        (enabled, "stale"),
    ] {
        let response = app.oneshot(request(query)).await.unwrap();
        assert!(!response.status().is_success());
        let payload = to_bytes(response.into_body(), 4096).await.unwrap();
        let body = String::from_utf8_lossy(&payload);
        assert!(
            body.contains("Product search is temporarily unavailable"),
            "{body}"
        );
        assert!(!body.contains("\"total\""));
    }
}

#[tokio::test]
async fn mounted_catalog_rejects_invalid_input_without_reporting_an_outage() {
    use rustok_search_storefront::transport::native_server_adapter::storefront_product_catalog_native;
    let _linked = storefront_product_catalog_native;

    let mut invalid_axis = request("lamp");
    *invalid_axis.body_mut() = Body::from(
        json!({"input": {
            "query": "lamp",
            "axisValues": [{"attributeId": "not-an-axis-id", "optionId": PRODUCT.to_string()}],
            "facetAxes": [],
            "inStockOnly": false
        }})
        .to_string(),
    );

    for invalid in [request("  "), invalid_axis] {
        let response = app(true, true, Some(true)).oneshot(invalid).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
        let payload = to_bytes(response.into_body(), 4096).await.unwrap();
        let body = String::from_utf8_lossy(&payload);
        assert!(body.contains("Invalid catalog search input"), "{body}");
        assert!(!body.contains("temporarily unavailable"), "{body}");
        assert!(!body.contains("\"total\""), "{body}");
    }
}
