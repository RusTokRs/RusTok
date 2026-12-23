//! Explicit embedded composition for private, named Product Search maintenance.
//! Nothing here selects a fallback provider or exposes a serving route.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use rustok_api::{PortActor, PortContext};
use rustok_channel_ports::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleSelector,
    ChannelPublicModuleTransactionReadPort, ReadChannelPublicModule,
};
use rustok_core::events::{
    ContractEventEnvelope, ContractEventPayload, DomainEvent, EventEnvelope, EventHandler,
    HandlerResult,
};
use rustok_core::{Error, Result};
use rustok_product::{CatalogService, ProductSearchVariantCommerceFacts};
use rustok_product_ports::{ProductVariantAxisSelection, VariantAxisValueInput};
use rustok_search::product_channel_projection::{
    MAX_PRODUCT_CHANNEL_REFRESH_BATCH, NamedProductSearchEventListener,
    ProductChannelDocumentFuture, ProductChannelPageFuture, ProductChannelProjectionScope,
    ProductChannelRefreshResult, fence_product_channel_event_fanout,
    page_managed_product_channel_scopes, page_managed_product_search_channel,
    rebuild_product_channel_scope, reconcile_managed_product_channel_scope,
    refresh_managed_product_channel_copy, reindex_product_channel_batch,
};
use rustok_search::{
    SearchResult,
    pg_engine::{
        MAX_NAMED_PRODUCT_SEARCH_VARIANTS, NamedProductSearchAdmission, NamedProductSearchError,
        NamedProductSearchInput, PgSearchEngine,
    },
};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

mod pilot;
pub use pilot::{ProductSearchPilotQuery, search_pilot_product_catalog};
mod deployment;
mod storefront;
pub use deployment::{ProductCatalogPilotEnrollment, configure_product_catalog_pilot};
pub use storefront::{
    StorefrontProductSearchItem, StorefrontProductSearchPage, StorefrontProductSearchUnavailable,
    search_storefront_product_pilot, storefront_product_catalog_provider,
};

type ChannelPort = Arc<dyn ChannelPublicModuleTransactionReadPort>;

fn scope_from(context: &PortContext, channel_id: Uuid) -> Result<ProductChannelProjectionScope> {
    let invalid_scope = || Error::Validation("Invalid named Product Search scope".into());
    Ok(ProductChannelProjectionScope {
        tenant_id: Uuid::parse_str(&context.tenant_id).map_err(|_| invalid_scope())?,
        channel_id,
        channel_slug: context.channel.clone().ok_or_else(invalid_scope)?,
        locale: context.locale.clone(),
    })
}

fn projector(
    catalog: Arc<CatalogService>,
    channel: ChannelPort,
    context: PortContext,
    channel_id: Uuid,
) -> impl for<'tx> FnMut(&'tx DatabaseTransaction, Uuid) -> ProductChannelDocumentFuture<'tx> {
    move |tx, product_id| {
        let catalog = catalog.clone();
        let channel = channel.clone();
        let context = context.clone();
        Box::pin(async move {
            Ok(catalog
                .project_channel_search_copy_in(tx, &*channel, context, product_id, channel_id)
                .await?
                .map(|copy| copy.into_document()))
        })
    }
}

/// Refresh exactly the already-admitted Product cohort.
pub async fn reindex_named_product_search_batch(
    db: &DatabaseConnection,
    catalog: Arc<CatalogService>,
    channel: ChannelPort,
    context: PortContext,
    channel_id: Uuid,
    products: &[Uuid],
) -> Result<ProductChannelRefreshResult> {
    let scope = scope_from(&context, channel_id)?;
    reindex_product_channel_batch(
        db,
        &scope,
        products,
        projector(catalog, channel, context, channel_id),
    )
    .await
}

/// Rebuild and enroll one exact channel and locale. The host must authorize
/// rebuilding the complete scope, not just a caller's individual Product IDs.
pub async fn rebuild_named_product_search_scope(
    db: &DatabaseConnection,
    catalog: Arc<CatalogService>,
    channel: ChannelPort,
    context: PortContext,
    channel_id: Uuid,
) -> Result<ProductChannelRefreshResult> {
    let scope = scope_from(&context, channel_id)?;
    let page = candidate_pages(
        catalog.clone(),
        channel.clone(),
        context.clone(),
        scope.clone(),
        CandidateRead::Rebuild,
    );
    rebuild_product_channel_scope(
        db,
        &scope,
        page,
        projector(catalog, channel, context, channel_id),
    )
    .await
}

/// Inclusive bounds in the currency's minor units.
#[derive(Clone)]
pub struct NamedProductPriceBounds {
    pub currency_code: String,
    pub minimum_minor: Option<i64>,
    pub maximum_minor: Option<i64>,
}

impl NamedProductPriceBounds {
    fn validate(&mut self) -> Result<()> {
        let invalid = || Error::Validation("Invalid named Product price filter".into());
        self.currency_code = rustok_core::money::normalize_currency_code(&self.currency_code)
            .map_err(|_| invalid())?;
        rustok_core::money::currency_exponent(&self.currency_code).map_err(|_| invalid())?;
        if self.minimum_minor.is_some_and(|value| value < 0)
            || self.maximum_minor.is_some_and(|value| value < 0)
            || self
                .minimum_minor
                .zip(self.maximum_minor)
                .is_some_and(|(min, max)| min > max)
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn includes(&self, amount_minor: i64) -> bool {
        self.minimum_minor.is_none_or(|min| amount_minor >= min)
            && self.maximum_minor.is_none_or(|max| amount_minor <= max)
    }
}

#[derive(Clone)]
pub enum NamedProductPriceFilter {
    /// Channel-selected catalog base price, not a contextual quote.
    Base(NamedProductPriceBounds),
    /// The host supplies the admitted region and authorizes any selected list
    /// for the audience. Pricing verifies Region ownership and currency and
    /// resolves the quote in the ranked snapshot.
    #[cfg(feature = "mod-pricing")]
    Effective {
        bounds: NamedProductPriceBounds,
        price_list_id: Option<Uuid>,
        region_id: Option<Uuid>,
        quantity: i32,
    },
}

type QuoteAmounts = BTreeMap<Uuid, Option<i64>>;

#[derive(Clone, Default)]
pub struct NamedProductCommerceFilter {
    pub price: Option<NamedProductPriceFilter>,
    pub in_stock_only: bool,
}

impl NamedProductCommerceFilter {
    fn validate(&mut self) -> Result<()> {
        match &mut self.price {
            Some(NamedProductPriceFilter::Base(bounds)) => bounds.validate(),
            #[cfg(feature = "mod-pricing")]
            Some(NamedProductPriceFilter::Effective {
                bounds,
                price_list_id,
                region_id,
                quantity,
            }) => {
                if *quantity < 1
                    || price_list_id.is_some_and(|id| id.is_nil())
                    || region_id.is_some_and(|id| id.is_nil())
                {
                    return Err(Error::Validation(
                        "Invalid named Product quote context".into(),
                    ));
                }
                bounds.validate()
            }
            None => Ok(()),
        }
    }

    fn matches(
        &self,
        sku: &ProductSearchVariantCommerceFacts,
        _quotes: Option<&QuoteAmounts>,
    ) -> Result<bool> {
        // Availability to order (including backorder) does not prove stock.
        if self.in_stock_only && !(sku.channel_stock_proven && sku.has_channel_stock) {
            return Ok(false);
        }
        match &self.price {
            None => Ok(true),
            Some(NamedProductPriceFilter::Base(bounds)) => {
                let Some(price) = sku
                    .channel_base_prices
                    .iter()
                    .find(|line| line.currency_code == bounds.currency_code)
                else {
                    return Ok(false);
                };
                let amount =
                    rustok_core::money::to_minor_units_exact(price.amount, &price.currency_code)
                        .map_err(|_| {
                            Error::Internal("Invalid Product base money in ranked admission".into())
                        })?;
                Ok(bounds.includes(amount))
            }
            #[cfg(feature = "mod-pricing")]
            Some(NamedProductPriceFilter::Effective { bounds, .. }) => {
                let amount = _quotes
                    .and_then(|batch| batch.get(&sku.variant_id))
                    .ok_or_else(|| {
                        Error::Internal("Pricing quote omitted an admitted SKU".into())
                    })?;
                Ok(amount.is_some_and(|amount| bounds.includes(amount)))
            }
        }
    }
}

/// Internal ranking only. The host supplies the trusted Channel and either
/// authorizes the whole scope or provides an exact authorized Product cohort.
/// A cohort never represents the entire catalog. No public serving is enabled.
pub async fn search_named_product_catalog(
    engine: &PgSearchEngine,
    catalog: Arc<CatalogService>,
    channel: ChannelPort,
    context: PortContext,
    channel_id: Uuid,
    input: NamedProductSearchInput,
    mut commerce: NamedProductCommerceFilter,
) -> std::result::Result<SearchResult, NamedProductSearchError> {
    let scope = scope_from(&context, channel_id)?;
    commerce.validate()?;
    let selection = ProductVariantAxisSelection::try_from(
        input
            .axis_pairs
            .iter()
            .map(|&(attribute_id, option_id)| VariantAxisValueInput {
                attribute_id,
                option_id,
            })
            .collect::<Vec<_>>(),
    )
    .map_err(|err| Error::Validation(err.to_string()))?;
    let facets = input.facet_axes.clone();
    let slug = scope.channel_slug.clone();
    let page = candidate_pages(
        catalog.clone(),
        channel.clone(),
        context.clone(),
        scope.clone(),
        CandidateRead::Ranked,
    );
    let deadline = context
        .deadline_ms
        .filter(|ms| *ms > 0)
        .ok_or_else(|| Error::Validation("Named Product Search requires a read deadline".into()))?;
    let read = engine.search_admitted_named_products(&scope, input, page, move |tx, read_scope| {
        let (catalog, channel, context, slug, selection, facets, commerce) = (
            catalog.clone(), channel.clone(), context.clone(), slug.clone(),
            selection.clone(), facets.clone(), commerce.clone(),
        );
        Box::pin(async move {
            let admission = CatalogService::admit_channel_search_in(
                tx, &*channel, context.clone(), channel_id,
            ).await?.ok_or_else(|| Error::Validation("Named Product Search channel is not admitted".into()))?;
            let axes = catalog.resolve_scoped_search_axis_admission_in(
                tx, read_scope, &selection, &facets, Some(&slug),
            ).await.map_err(|err| Error::External(format!("Named Product Search axis admission failed: {err}")))?;
            if axes.products.values().map(|entry| entry.variants.len()).sum::<usize>()
                > MAX_NAMED_PRODUCT_SEARCH_VARIANTS
            {
                return Err(NamedProductSearchError::SkuBudgetExceeded);
            }
            let profile_enabled = tracing::enabled!(target: "rustok_search::named_product_profile", tracing::Level::DEBUG);
            let quote_started = profile_enabled.then(std::time::Instant::now);
            // Quote bounded SKU batches, never result pages or separate snapshots.
            let quotes: Option<QuoteAmounts> = match &commerce.price {
                #[cfg(feature = "mod-pricing")]
                Some(NamedProductPriceFilter::Effective { bounds, price_list_id, region_id, quantity }) => {
                    let variants: Vec<_> = axes.products.values()
                        .flat_map(|product| product.variants.keys().copied())
                        .collect();
                    let quote_context = rustok_pricing::PriceResolutionContext {
                        currency_code: bounds.currency_code.clone(),
                        region_id: *region_id,
                        price_list_id: *price_list_id,
                        channel_id: Some(channel_id),
                        channel_slug: Some(slug.clone()),
                        quantity: Some(*quantity),
                    };
                    let mut prices = BTreeMap::new();
                    let batches = variants.chunks(rustok_pricing::MAX_PRICE_RESOLUTION_VARIANTS)
                        .chain(variants.is_empty().then_some(variants.as_slice()));
                    #[cfg(feature = "mod-region")]
                    let region_currency: Option<rustok_pricing::PricingRegionCurrencyTransactionRead> = Some(rustok_region::read_region_currency_projection_in_tx);
                    #[cfg(not(feature = "mod-region"))]
                    let region_currency = None;
                    let product_reference = rustok_product::in_process_product_variant_pricing_reference_port();
                    for batch in batches {
                        let mut resolved = rustok_pricing::PricingService::resolve_admitted_catalog_prices_in(
                            tx, &context, batch.to_vec(), quote_context.clone(), Some(product_reference.as_ref()), region_currency,
                        ).await.map_err(|err| Error::External(format!("Named Product Pricing quote failed: {}", err.code)))?;
                        prices.append(&mut resolved);
                    }
                    let amounts = prices.into_iter().map(|(id, price)| {
                        let amount = price.map(|resolved| {
                            if resolved.currency_code != bounds.currency_code {
                                return Err(Error::Internal("Pricing quote returned a foreign currency".into()));
                            }
                            rustok_core::money::to_minor_units_exact(resolved.amount, &resolved.currency_code)
                                .map_err(|_| Error::Internal("Invalid Pricing quote money".into()))
                        }).transpose()?;
                        Ok((id, amount))
                    }).collect::<Result<QuoteAmounts>>()?;
                    Some(amounts)
                }
                _ => None,
            };
            let quote_us = quote_started.map(|started| {
                if quotes.is_some() { started.elapsed().as_micros() as u64 } else { 0 }
            });
            let mut documents = BTreeMap::new();
            let mut eligible_skus = (commerce.price.is_some() || commerce.in_stock_only)
                .then(BTreeMap::new);
            let invalid = || Error::External("Named Product Search owner returned inconsistent facts".into());
            let product_ids: Vec<_> = axes.products.keys().copied().collect();
            let projection_started = profile_enabled.then(std::time::Instant::now);
            let copies = catalog.project_admitted_channel_search_copies(&admission, &product_ids).await?;
            if let (Some(quote_us), Some(started)) = (quote_us, projection_started) {
                tracing::debug!(target: "rustok_search::named_product_profile",
                    quote_us, projection_us = started.elapsed().as_micros() as u64,
                    "Named Product Search owner batch");
            }
            if !copies.keys().eq(axes.products.keys()) {
                return Err(invalid().into());
            }
            for (id, copy) in copies {
                let witness = axes.products.get(&id).ok_or_else(invalid)?;
                if let Some(eligible) = &mut eligible_skus {
                    let facts = copy.variant_commerce();
                    let ids: BTreeSet<_> = facts.iter().map(|sku| sku.variant_id).collect();
                    if facts.len() != ids.len() || !ids.iter().eq(witness.variants.keys()) {
                        return Err(invalid().into());
                    }
                    let mut matching = BTreeSet::new();
                    for sku in facts {
                        if commerce.matches(sku, quotes.as_ref())? {
                            matching.insert(sku.variant_id);
                        }
                    }
                    eligible.insert(id, matching);
                }
                documents.insert(id, copy.into_document());
            }
            Ok(NamedProductSearchAdmission { axes, documents, eligible_skus })
        })
    });
    tokio::time::timeout(Duration::from_millis(deadline.min(30_000)), read)
        .await
        .map_err(|_| NamedProductSearchError::DeadlineExceeded)?
}

#[derive(Clone, Copy)]
enum CandidateRead {
    Rebuild,
    Ranked,
    PilotEnrollment,
}

fn candidate_pages(
    catalog: Arc<CatalogService>,
    channel: ChannelPort,
    context: PortContext,
    scope: ProductChannelProjectionScope,
    read: CandidateRead,
) -> impl for<'tx> FnMut(&'tx DatabaseTransaction, Option<Uuid>) -> ProductChannelPageFuture<'tx> {
    move |tx, after| {
        let (catalog, channel, context, scope) = (
            catalog.clone(),
            channel.clone(),
            context.clone(),
            scope.clone(),
        );
        Box::pin(async move {
            if after.is_none()
                && !channel
                    .is_public_module_available_in(
                        tx,
                        context,
                        ReadChannelPublicModule {
                            channel: ChannelPublicModuleSelector::IdAndSlug {
                                id: scope.channel_id,
                                slug: scope.channel_slug.clone(),
                            },
                            module_slug: "commerce".into(),
                        },
                    )
                    .await
                    .map_err(|error| {
                        Error::External(format!(
                            "Named Product Search admission failed: {}",
                            error.code
                        ))
                    })?
            {
                return Err(Error::Validation(
                    "Named Product Search scope is not admitted".into(),
                ));
            }
            let (channel_slug, page_size) = match read {
                CandidateRead::Rebuild => (None, MAX_PRODUCT_CHANNEL_REFRESH_BATCH),
                CandidateRead::Ranked => (
                    Some(scope.channel_slug.as_str()),
                    rustok_search_ports::embedded::MAX_PRODUCT_AXIS_READ_PRODUCTS,
                ),
                CandidateRead::PilotEnrollment => (
                    Some(scope.channel_slug.as_str()),
                    MAX_PRODUCT_CHANNEL_REFRESH_BATCH,
                ),
            };
            catalog
                .page_named_search_candidates_in(
                    tx,
                    scope.tenant_id,
                    &scope.locale,
                    channel_slug,
                    after,
                    page_size,
                )
                .await
        })
    }
}

/// Put this optional binding in the Search module runtime extensions only when
/// the host selected the supplied local providers. Merely compiling Product
/// never subscribes a deployment to the private projection.
pub fn named_product_search_event_listener(
    db: DatabaseConnection,
    catalog: Arc<CatalogService>,
    channel: ChannelPort,
) -> NamedProductSearchEventListener {
    NamedProductSearchEventListener(Arc::new(NamedProductSearchListener {
        db,
        catalog,
        channel,
        pilot_scope: None,
    }))
}

fn scoped_named_product_search_event_listener(
    db: DatabaseConnection,
    catalog: Arc<CatalogService>,
    channel: ChannelPort,
    scope: ProductChannelProjectionScope,
) -> NamedProductSearchEventListener {
    NamedProductSearchEventListener(Arc::new(NamedProductSearchListener {
        db,
        catalog,
        channel,
        pilot_scope: Some(scope),
    }))
}

struct NamedProductSearchListener {
    db: DatabaseConnection,
    catalog: Arc<CatalogService>,
    channel: ChannelPort,
    pilot_scope: Option<ProductChannelProjectionScope>,
}

impl NamedProductSearchListener {
    fn includes_scope(&self, scope: &ProductChannelProjectionScope) -> bool {
        self.pilot_scope.as_ref().is_none_or(|pilot| {
            pilot.tenant_id == scope.tenant_id
                && pilot.channel_id == scope.channel_id
                && pilot.locale == scope.locale
        })
    }
}

#[async_trait]
impl EventHandler for NamedProductSearchListener {
    fn name(&self) -> &'static str {
        "search_named_product_projection"
    }

    fn handles(&self, event: &DomainEvent) -> bool {
        event_product_id(event).is_some()
    }

    async fn handle(&self, envelope: &EventEnvelope) -> HandlerResult {
        let product_id = event_product_id(&envelope.event)
            .filter(|id| !id.is_nil())
            .ok_or_else(|| Error::Validation("Invalid named Product Search event".into()))?;
        if self
            .pilot_scope
            .as_ref()
            .is_some_and(|scope| scope.tenant_id != envelope.tenant_id)
        {
            return Ok(());
        }
        fence_product_channel_event_fanout(&self.db, envelope.tenant_id).await?;
        let mut after: Option<(Uuid, String)> = None;
        loop {
            let scopes = page_managed_product_channel_scopes(
                &self.db,
                envelope.tenant_id,
                after.as_ref().map(|(id, locale)| (*id, locale.as_str())),
            )
            .await?;
            let Some(last) = scopes.last() else {
                return Ok(());
            };
            after = Some((last.channel_id, last.locale.clone()));
            for scope in scopes
                .into_iter()
                .filter(|scope| self.includes_scope(scope))
            {
                refresh_managed_product_channel_copy(
                    &self.db,
                    &scope,
                    product_id,
                    managed_projector(self.catalog.clone(), self.channel.clone(), envelope.id),
                )
                .await?;
            }
        }
    }

    fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
        matches!(payload, ContractEventPayload::SalesChannelIndexRefresh(_))
    }

    async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> HandlerResult {
        let invalid = || Error::Validation("Invalid named Product Search Channel event".into());
        envelope
            .validate_registered_schema()
            .map_err(|_| invalid())?;
        let ContractEventPayload::SalesChannelIndexRefresh(fact) =
            envelope.payload().map_err(|_| invalid())?
        else {
            return Err(invalid());
        };
        let minimum = fact.source_version;
        if self.pilot_scope.as_ref().is_some_and(|scope| {
            scope.tenant_id != envelope.tenant_id() || scope.channel_id != fact.channel_id
        }) {
            return Ok(());
        }
        fence_product_channel_event_fanout(&self.db, envelope.tenant_id()).await?;
        let mut after = None;
        loop {
            let scopes = page_managed_product_search_channel(
                &self.db,
                envelope.tenant_id(),
                fact.channel_id,
                after.as_deref(),
            )
            .await?;
            let Some(last) = scopes.last() else {
                return Ok(());
            };
            after = Some(last.locale.clone());
            for scope in scopes
                .into_iter()
                .filter(|scope| self.includes_scope(scope))
            {
                let catalog = self.catalog.clone();
                let channel = self.channel.clone();
                let tenant_id = scope.tenant_id;
                let channel_id = scope.channel_id;
                let context = owner_context(&scope, envelope.id());
                let locale = scope.locale.clone();
                reconcile_managed_product_channel_scope(
                    &self.db,
                    &scope,
                    |tx| {
                        Box::pin(async move {
                            channel
                                .current_public_module_slug_in(
                                    tx, context, channel_id, "commerce", minimum,
                                )
                                .await
                                .map_err(|error| {
                                    Error::External(format!(
                                        "Named Product Search Channel revision read failed: {}",
                                        error.code
                                    ))
                                })
                        })
                    },
                    |tx, after| {
                        let (catalog, locale) = (catalog.clone(), locale.clone());
                        Box::pin(async move {
                            catalog
                                .page_named_search_candidates_in(
                                    tx,
                                    tenant_id,
                                    &locale,
                                    None,
                                    after,
                                    MAX_PRODUCT_CHANNEL_REFRESH_BATCH,
                                )
                                .await
                        })
                    },
                    managed_projector(self.catalog.clone(), self.channel.clone(), envelope.id()),
                )
                .await?;
            }
        }
    }
}

fn owner_context(scope: &ProductChannelProjectionScope, event_id: Uuid) -> PortContext {
    PortContext::new(
        scope.tenant_id.to_string(),
        PortActor::service("search-named-product-projection"),
        scope.locale.clone(),
        event_id.to_string(),
    )
    .with_claim(CHANNEL_PUBLIC_MODULE_READ_CLAIM)
    .with_channel(scope.channel_slug.clone())
    .with_deadline(Duration::from_secs(5))
}

fn managed_projector(
    catalog: Arc<CatalogService>,
    channel: ChannelPort,
    event_id: Uuid,
) -> impl for<'tx> FnMut(
    &'tx DatabaseTransaction,
    ProductChannelProjectionScope,
    Uuid,
) -> ProductChannelDocumentFuture<'tx> {
    move |tx, scope, product_id| {
        let (catalog, channel) = (catalog.clone(), channel.clone());
        Box::pin(async move {
            Ok(catalog
                .project_channel_search_copy_in(
                    tx,
                    &*channel,
                    owner_context(&scope, event_id),
                    product_id,
                    scope.channel_id,
                )
                .await?
                .map(|copy| copy.into_document()))
        })
    }
}

fn event_product_id(event: &DomainEvent) -> Option<Uuid> {
    match event {
        DomainEvent::ProductCreated { product_id }
        | DomainEvent::ProductUpdated { product_id }
        | DomainEvent::ProductPublished { product_id }
        | DomainEvent::ProductUnpublished { product_id }
        | DomainEvent::ProductArchived { product_id }
        | DomainEvent::ProductDeleted { product_id }
        | DomainEvent::ProductPrimaryCategoryChanged { product_id, .. }
        | DomainEvent::ProductCategoryAssignmentsChanged { product_id }
        | DomainEvent::ProductAttributeValuesChanged { product_id }
        | DomainEvent::VariantCreated { product_id, .. }
        | DomainEvent::VariantUpdated { product_id, .. }
        | DomainEvent::VariantDeleted { product_id, .. }
        | DomainEvent::InventoryUpdated { product_id, .. }
        | DomainEvent::InventoryLow { product_id, .. }
        | DomainEvent::PriceUpdated { product_id, .. } => Some(*product_id),
        _ => None,
    }
}
