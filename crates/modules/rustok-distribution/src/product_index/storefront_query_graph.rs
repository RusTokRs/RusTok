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

fn channel_scope(channel: Option<&str>) -> Option<String> {
    channel
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(str::to_ascii_lowercase)
}

#[async_trait::async_trait]
impl ProductStorefrontCatalogListPort for ProductDirectList {
    async fn list_filtered_published_products(
        &self,
        mut context: PortContext,
        request: FilteredPublishedProductsRequest,
    ) -> Result<StorefrontProductList, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if channel_scope(context.channel.as_deref())
            != channel_scope(request.public_channel_slug.as_deref())
        {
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
