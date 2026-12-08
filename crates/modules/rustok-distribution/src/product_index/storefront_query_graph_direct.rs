use std::{sync::Arc, time::Duration};

use rustok_api::{PortCallPolicy, PortContext, PortError};
use rustok_index::application::{DirectQueryPlan, DirectQueryTimeout};
use rustok_product::{
    FilteredPublishedProductsRequest, ProductCatalogReadPort, ProductCatalogReadRuntime,
    ProductStorefrontCatalogListPort, ProductStorefrontCatalogListRuntime, StorefrontProductList,
};

const OPERATION: &str = "list_filtered_published_products";

/// Binds the one Product list operation to the owner already selected by host composition.
/// An external Product runtime stays external. Nothing in this binding can query Index storage.
pub fn compose_product_storefront_catalog_list(
    selected: &ProductCatalogReadRuntime,
) -> ProductStorefrontCatalogListRuntime {
    ProductStorefrontCatalogListRuntime::new(Arc::new(ProductDirectList {
        owner: selected.read_port(),
    }))
}

struct ProductDirectList {
    owner: Arc<dyn ProductCatalogReadPort>,
}

#[derive(Debug)]
struct ProductDirectError(PortError);

impl From<DirectQueryTimeout> for ProductDirectError {
    fn from(_: DirectQueryTimeout) -> Self {
        Self(PortError::timeout(
            "product.storefront_read_timeout",
            "Product storefront read exceeded its request budget",
        ))
    }
}

#[async_trait::async_trait]
impl ProductStorefrontCatalogListPort for ProductDirectList {
    async fn list_filtered_published_products(
        &self,
        mut context: PortContext,
        request: FilteredPublishedProductsRequest,
    ) -> Result<StorefrontProductList, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        // Both transports copy the same trusted channel into the context and owner request.
        if context.channel != request.public_channel_slug {
            return Err(PortError::validation(
                "product.storefront_catalog_channel_scope_mismatch",
                "the Product list channel does not match the trusted request scope",
            ));
        }
        let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
        let plan = DirectQueryPlan::within(OPERATION, budget)
            .ok_or_else(|| ProductDirectError::from(DirectQueryTimeout).0)?;
        plan.execute(|remaining| async move {
            context = context.with_deadline(remaining);
            self.owner
                .list_filtered_published_products(context, request)
                .await
                .map_err(ProductDirectError)
        })
        .await
        .map_err(|error| error.0)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use rustok_api::{PortActor, PortErrorKind};
    use rustok_product::{
        ProductCatalogReadProfile, ProductProjectionRequest, PublishedProductsRequest,
        StorefrontProductListQuery, VariantProductProjectionRequest, dto::ProductResponse,
    };
    use rustok_product_ports::grpc::{
        GrpcProductCatalogReadProvider, ProductCatalogGrpcOperation, ProductCatalogGrpcService,
        TrustedProductCatalogAuthority,
        proto::product_catalog_read_service_server::ProductCatalogReadServiceServer,
    };
    use tokio::sync::oneshot;
    use tokio_stream::wrappers::TcpListenerStream;
    use tonic::transport::{Endpoint, Server};
    use uuid::Uuid;

    use super::*;

    #[derive(Default)]
    struct Probe(Mutex<Vec<(PortContext, FilteredPublishedProductsRequest)>>);

    #[async_trait::async_trait]
    impl ProductCatalogReadPort for Probe {
        async fn read_product_projection(
            &self,
            _: PortContext,
            _: ProductProjectionRequest,
        ) -> Result<ProductResponse, PortError> {
            panic!("not the selected owner operation")
        }

        async fn read_variant_product_projection(
            &self,
            _: PortContext,
            _: VariantProductProjectionRequest,
        ) -> Result<ProductResponse, PortError> {
            panic!("not the selected owner operation")
        }

        async fn list_published_products(
            &self,
            _: PortContext,
            _: PublishedProductsRequest,
        ) -> Result<StorefrontProductList, PortError> {
            panic!("not the selected owner operation")
        }

        async fn list_filtered_published_products(
            &self,
            context: PortContext,
            request: FilteredPublishedProductsRequest,
        ) -> Result<StorefrontProductList, PortError> {
            self.0
                .lock()
                .unwrap()
                .push((context.clone(), request.clone()));
            match context.correlation_id.as_str() {
                "denial" => Err(PortError::forbidden(
                    "product.test_denial",
                    "denied by owner",
                )),
                "timeout" => std::future::pending().await,
                "unavailable" => Err(PortError::unavailable(
                    "product.test_unavailable",
                    "owner unavailable",
                )),
                _ => Ok(StorefrontProductList {
                    applied_brand_id: request.brand_id,
                    items: vec![],
                    total: 0,
                    page: request.query.page,
                    per_page: request.query.per_page,
                    has_next: false,
                }),
            }
        }
    }

    fn context(tenant: Uuid, correlation: &str) -> PortContext {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("catalog_test"),
            "fi",
            correlation,
        )
        .with_deadline(Duration::from_secs(2))
        .with_traceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
    }

    fn request() -> FilteredPublishedProductsRequest {
        FilteredPublishedProductsRequest {
            brand_id: Some(Uuid::from_u128(35)),
            locale: Some("fi".into()),
            fallback_locale: Some("en".into()),
            public_channel_slug: None,
            query: StorefrontProductListQuery {
                page: 835,
                search: Some("50%".into()),
                currency_code: Some("EUR".into()),
                ..Default::default()
            },
        }
    }

    #[tokio::test]
    async fn storefront_direct_keeps_scope_page_and_failures_and_dispatches_once() {
        let probe = Arc::new(Probe::default());
        let selected = ProductCatalogReadRuntime::new(
            probe.clone(),
            ProductCatalogReadProfile::EmbeddedNative,
        );
        let route = compose_product_storefront_catalog_list(&selected);
        let tenant = Uuid::from_u128(18);
        let input = request();
        let expected = context(tenant, "empty");
        let page = route
            .list_filtered_published_products(expected.clone(), input.clone())
            .await
            .unwrap();
        assert_eq!(page.page, input.query.page);
        assert_eq!(page.applied_brand_id, input.brand_id);
        assert_eq!(page.total, 0);
        assert!(page.items.is_empty());

        for (trigger, kind, code) in [
            ("denial", PortErrorKind::Forbidden, "product.test_denial"),
            (
                "unavailable",
                PortErrorKind::Unavailable,
                "product.test_unavailable",
            ),
            (
                "timeout",
                PortErrorKind::Timeout,
                "product.storefront_read_timeout",
            ),
        ] {
            let result = route
                .list_filtered_published_products(
                    context(tenant, trigger).with_deadline(Duration::from_millis(40)),
                    input.clone(),
                )
                .await
                .unwrap_err();
            assert_eq!(result.kind, kind);
            assert_eq!(result.code, code);
        }
        let mismatch = route
            .list_filtered_published_products(
                context(tenant, "bad_channel").with_channel("online"),
                input.clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(mismatch.kind, PortErrorKind::Validation);
        let expired = route
            .list_filtered_published_products(
                context(tenant, "expired").with_deadline(Duration::ZERO),
                input.clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(expired.kind, PortErrorKind::Timeout);
        let calls = probe.0.lock().unwrap();
        assert_eq!(calls.len(), 4);
        let (mut seen, routed) = calls[0].clone();
        assert!(seen.deadline_ms.is_some_and(|ms| ms > 0 && ms <= 2_000));
        seen.deadline_ms = expected.deadline_ms;
        assert_eq!(seen, expected);
        assert_eq!(routed, input);
        assert_eq!(calls[1].0.correlation_id, "denial");
        assert_eq!(calls[2].0.correlation_id, "unavailable");
        assert_eq!(calls[3].0.correlation_id, "timeout");
    }

    #[tokio::test]
    async fn storefront_direct_keeps_the_selected_grpc_owner_without_local_fallback() {
        let tenant = Uuid::from_u128(26);
        let probe = Arc::new(Probe::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown, stop) = oneshot::channel();
        let authority = TrustedProductCatalogAuthority::new(
            tenant.to_string(),
            PortActor::service("trusted-product-owner"),
        )
        .allow_operation(ProductCatalogGrpcOperation::ListFilteredPublishedProducts);
        let service = ProductCatalogReadServiceServer::with_interceptor(
            ProductCatalogGrpcService::new(probe.clone()),
            move |mut request: tonic::Request<()>| {
                request.extensions_mut().insert(authority.clone());
                Ok(request)
            },
        );
        let server = tokio::spawn(async move {
            Server::builder()
                .add_service(service)
                .serve_with_incoming_shutdown(TcpListenerStream::new(listener), async {
                    drop(stop.await);
                })
                .await
                .unwrap();
        });
        let provider = GrpcProductCatalogReadProvider::connect(
            Endpoint::from_shared(format!("http://{address}"))
                .unwrap()
                .connect_timeout(Duration::from_secs(2)),
        )
        .await
        .unwrap();
        let route = compose_product_storefront_catalog_list(&ProductCatalogReadRuntime::external(
            Arc::new(provider),
        ));
        let input = request();
        let result = route
            .list_filtered_published_products(context(tenant, "empty"), input.clone())
            .await
            .unwrap();
        assert_eq!(result.applied_brand_id, input.brand_id);
        assert_eq!(result.page, input.query.page);
        let error = route
            .list_filtered_published_products(context(tenant, "unavailable"), input.clone())
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Unavailable);
        assert_eq!(error.code, "product.test_unavailable");
        shutdown.send(()).unwrap();
        server.await.unwrap();
        let post_shutdown = route
            .list_filtered_published_products(context(tenant, "offline"), input.clone())
            .await
            .unwrap_err();
        assert_eq!(post_shutdown.kind, PortErrorKind::Unavailable);
        let calls = probe.0.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for (ctx, req) in calls.iter() {
            assert_eq!(ctx.tenant_id, tenant.to_string());
            assert_eq!(ctx.actor, PortActor::service("trusted-product-owner"));
            assert_eq!(req, &input);
        }
    }
}
