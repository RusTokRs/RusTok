//! Explicit embedded server composition for a single Product Search scope.

use super::{
    CandidateRead, ChannelPort, DatabaseConnection, Duration, Error,
    NativeProductNamedSearchReadPort, PgSearchEngine, ProductChannelProjectionScope, Result, Uuid,
    candidate_pages, owner_context, projector, storefront_product_catalog_provider,
};
use rustok_core::ModuleRuntimeExtensions;
use rustok_product::ProductCatalogReadRuntime;
use rustok_search::{
    SearchAudienceClass, SearchAudienceRegistry,
    pg_engine::MAX_NAMED_PRODUCT_SEARCH_CANDIDATES,
    product_channel_projection::{
        MAX_PRODUCT_CHANNEL_REFRESH_BATCH, NamedProductSearchEventListener,
        ProductChannelPageFuture, is_product_channel_scope_enrolled, rebuild_product_channel_scope,
    },
    storefront_product_catalog::SharedStorefrontProductCatalogSearch,
};
use sea_orm::{DatabaseTransaction, DbBackend};
use std::sync::Arc;
use tokio::sync::{Mutex, OnceCell};

pub struct ProductCatalogPilotEnrollment {
    db: DatabaseConnection,
    catalog: Arc<NativeProductNamedSearchReadPort>,
    channel: ChannelPort,
    scope: ProductChannelProjectionScope,
}

impl ProductCatalogPilotEnrollment {
    /// Explicitly prepare the first complete corpus. A restart does not
    /// rewrite an enrolled scope. Failure leaves no partial enrollment.
    pub async fn ensure_enrolled(&self) -> Result<()> {
        let prepare = async {
            if is_product_channel_scope_enrolled(&self.db, &self.scope).await? {
                return Ok(());
            }
            let context = owner_context(&self.scope, Uuid::new_v4());
            let owner_page = candidate_pages(
                self.catalog.clone(),
                self.channel.clone(),
                context.clone(),
                self.scope.clone(),
                CandidateRead::PilotEnrollment,
            );
            let page = bounded_enrollment_pages(owner_page);
            rebuild_product_channel_scope(
                &self.db,
                &self.scope,
                page,
                projector(
                    self.catalog.clone(),
                    self.channel.clone(),
                    context,
                    self.scope.channel_id,
                ),
            )
            .await?;
            Ok(())
        };
        tokio::time::timeout(Duration::from_secs(30), prepare)
            .await
            .map_err(|_| {
                Error::External("Product catalog pilot enrollment exceeded 30 seconds".into())
            })?
    }
}

/// Both the consumer and the refresh listener must use the selected embedded
/// Product owner and the same Channel transaction port. Never create fallback
/// readers for external or partially installed owners.
pub fn configure_product_catalog_pilot(
    extensions: &mut ModuleRuntimeExtensions,
    db: &DatabaseConnection,
    scope: ProductChannelProjectionScope,
) -> Result<()> {
    if db.get_database_backend() != DbBackend::Postgres
        || extensions.contains::<Arc<ProductCatalogPilotEnrollment>>()
        || extensions.contains::<SharedStorefrontProductCatalogSearch>()
        || extensions.contains::<NamedProductSearchEventListener>()
        || extensions
            .get::<SearchAudienceRegistry>()
            .and_then(|registry| registry.audience_class("commerce"))
            != Some(SearchAudienceClass::Public)
    {
        return Err(Error::Validation(
            "Product Search pilot requires a unique PostgreSQL composition with public Commerce"
                .into(),
        ));
    }
    type ProductRead = Arc<NativeProductNamedSearchReadPort>;
    let catalog = extensions.get::<Option<ProductRead>>().cloned()
        .unwrap_or_else(|| extensions.get::<ProductRead>().cloned().or_else(|| {
            extensions.get::<ProductCatalogReadRuntime>()
                .and_then(ProductCatalogReadRuntime::named_search_projection_port)
        }))
        .ok_or_else(|| Error::Validation("Product Search pilot requires the selected embedded Product owner with Pricing, Inventory and Taxonomy".into()))?;
    let channel = extensions
        .get::<Option<ChannelPort>>()
        .cloned()
        .unwrap_or_else(|| extensions.get::<ChannelPort>().cloned())
        .ok_or_else(|| {
            Error::Validation(
                "Product Search pilot requires the selected native Channel transaction capability"
                    .into(),
            )
        })?;
    extensions.insert(storefront_product_catalog_provider(
        PgSearchEngine::new(db.clone()),
        catalog.clone(),
        channel.clone(),
        scope.clone(),
    ));
    extensions.insert(super::scoped_named_product_search_event_listener(
        db.clone(),
        catalog.clone(),
        channel.clone(),
        scope.clone(),
    ));
    extensions.insert(Arc::new(ProductCatalogPilotEnrollment {
        db: db.clone(),
        catalog,
        channel,
        scope,
    }));
    Ok(())
}

fn bounded_enrollment_pages<P>(
    page: P,
) -> impl for<'tx> FnMut(&'tx DatabaseTransaction, Option<Uuid>) -> ProductChannelPageFuture<'tx>
where
    P: for<'tx> FnMut(&'tx DatabaseTransaction, Option<Uuid>) -> ProductChannelPageFuture<'tx>
        + Send
        + 'static,
{
    let owner = Arc::new(Mutex::new(page));
    let ids = Arc::new(OnceCell::<Vec<Uuid>>::new());
    move |tx, after| {
        let (owner, ids) = (owner.clone(), ids.clone());
        Box::pin(async move {
            // Search calls the first page while holding the enrollment fence,
            // before deleting any prior rows. Prove the full visible set in
            // that same snapshot, then serve immutable bounded slices.
            let all = ids
                .get_or_try_init(|| async {
                    let mut page = owner.lock().await;
                    let mut all = Vec::new();
                    loop {
                        let cursor = all.last().copied();
                        let batch = page(tx, cursor).await?;
                        if batch.len() > MAX_PRODUCT_CHANNEL_REFRESH_BATCH
                            || batch.iter().any(Uuid::is_nil)
                            || batch.windows(2).any(|pair| pair[0] >= pair[1])
                            || cursor
                                .zip(batch.first())
                                .is_some_and(|(last, first)| last >= *first)
                        {
                            return Err(Error::Validation(
                                "Product catalog pilot owner page did not advance".into(),
                            ));
                        }
                        if all.len() + batch.len() > MAX_NAMED_PRODUCT_SEARCH_CANDIDATES {
                            return Err(Error::Validation(
                                "Product catalog pilot enrollment exceeds 512 visible Products"
                                    .into(),
                            ));
                        }
                        let last_page = batch.len() < MAX_PRODUCT_CHANNEL_REFRESH_BATCH;
                        all.extend(batch);
                        if last_page {
                            return Ok(all);
                        }
                    }
                })
                .await?;
            let start = after.map_or(0, |id| all.partition_point(|candidate| *candidate <= id));
            Ok(all
                .iter()
                .skip(start)
                .take(MAX_PRODUCT_CHANNEL_REFRESH_BATCH)
                .copied()
                .collect())
        })
    }
}
