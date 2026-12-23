use rustok_api::{PortContext, PortError};
use std::sync::Arc;

/// The mounted filtered list operation. Facets and other reads retain their existing
/// owner ports; this binding does not replace or wrap the entire Product read runtime.
#[async_trait::async_trait]
pub trait ProductStorefrontCatalogListPort: Send + Sync {
    async fn list_filtered_published_products(
        &self,
        context: PortContext,
        request: crate::FilteredPublishedProductsRequest,
    ) -> Result<crate::StorefrontProductList, PortError>;
}

#[derive(Clone)]
pub struct ProductStorefrontCatalogListRuntime {
    port: Arc<dyn ProductStorefrontCatalogListPort>,
}

impl ProductStorefrontCatalogListRuntime {
    pub fn new(port: Arc<dyn ProductStorefrontCatalogListPort>) -> Self {
        Self { port }
    }

    pub async fn list_filtered_published_products(
        &self,
        context: PortContext,
        request: crate::FilteredPublishedProductsRequest,
    ) -> Result<crate::StorefrontProductList, PortError> {
        let tag_id = request.query.tag_id;
        let price_filter = request.query.price_filter.clone();
        let page = self
            .port
            .list_filtered_published_products(context, request)
            .await?;
        if page.applied_tag_id != tag_id {
            return Err(PortError::invariant_violation(
                "product.storefront_catalog_tag_scope_mismatch",
                "the Product catalog provider did not apply the requested tag",
            ));
        }
        if page.applied_price_filter != price_filter {
            return Err(PortError::invariant_violation(
                "product.storefront_catalog_price_scope_mismatch",
                "the Product catalog provider did not apply the requested price filter",
            ));
        }
        Ok(page)
    }

    pub fn missing_binding() -> PortError {
        PortError::unavailable(
            "product.storefront_catalog_list_binding_unavailable",
            "the Product storefront catalog list binding is unavailable",
        )
    }
}

/// Buyer detail hydration selected by the host. This does not change owner
/// identity reads, pricing quotes, checkout, or other catalog operations.
#[async_trait::async_trait]
pub trait ProductStorefrontStockHydrator: Send + Sync {
    async fn hydrate_storefront_stock(
        &self,
        context: PortContext,
        product: &mut crate::dto::ProductResponse,
    ) -> Result<(), PortError>;
}

/// Selected buyer detail includes the owner's stock hydration policy.
#[async_trait::async_trait]
pub trait ProductStorefrontDetailReadPort: Send + Sync {
    async fn read_storefront_detail(
        &self,
        context: PortContext,
        request: crate::StorefrontProductProjectionRequest,
    ) -> Result<Option<crate::dto::ProductResponse>, PortError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortActor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ListProbe {
        calls: AtomicUsize,
        substitute_tag: bool,
        substitute_price: bool,
    }

    #[async_trait::async_trait]
    impl ProductStorefrontCatalogListPort for ListProbe {
        async fn list_filtered_published_products(
            &self,
            _: PortContext,
            request: crate::FilteredPublishedProductsRequest,
        ) -> Result<crate::StorefrontProductList, PortError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(crate::StorefrontProductList {
                applied_brand_id: request.brand_id,
                applied_tag_id: if self.substitute_tag {
                    None
                } else {
                    request.query.tag_id
                },
                applied_price_filter: if self.substitute_price {
                    None
                } else {
                    request.query.price_filter
                },
                price_filter_available: Some(true),
                items: Vec::new(),
                total: 0,
                page: request.query.page,
                per_page: request.query.per_page,
                has_next: false,
            })
        }
    }

    #[tokio::test]
    async fn public_product_list_binding_checks_exact_scope_even_on_empty_page() {
        let request = crate::FilteredPublishedProductsRequest {
            brand_id: None,
            locale: Some("en".into()),
            fallback_locale: None,
            public_channel_slug: None,
            query: crate::StorefrontProductListQuery {
                tag_id: Some(uuid::Uuid::new_v4()),
                price_filter: crate::StorefrontPriceFilter::from_wire(
                    Some("USD"),
                    Some("10"),
                    None,
                )
                .unwrap(),
                ..Default::default()
            },
        };
        let context = PortContext::new(
            uuid::Uuid::new_v4().to_string(),
            PortActor::service("fixture"),
            "en",
            "selected-list-proof",
        );
        for (tag, price, expected) in [
            (false, false, None),
            (
                true,
                false,
                Some("product.storefront_catalog_tag_scope_mismatch"),
            ),
            (
                false,
                true,
                Some("product.storefront_catalog_price_scope_mismatch"),
            ),
        ] {
            let owner = Arc::new(ListProbe {
                calls: AtomicUsize::new(0),
                substitute_tag: tag,
                substitute_price: price,
            });
            let binding = ProductStorefrontCatalogListRuntime::new(owner.clone());
            let result = binding
                .list_filtered_published_products(context.clone(), request.clone())
                .await;
            match expected {
                None => assert_eq!(result.unwrap().total, 0),
                Some(code) => assert_eq!(result.unwrap_err().code, code),
            }
            assert_eq!(owner.calls.load(Ordering::SeqCst), 1);
        }
    }
}
