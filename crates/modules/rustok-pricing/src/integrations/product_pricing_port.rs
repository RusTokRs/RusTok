//! Adapter implementing `rustok_product::ProductPricingPort` for the Product catalog.
//!
//! Provides transactional price authoring/cleanup and catalog price projections without
//! exposing private Pricing persistence entities or table structures to Product.
use rust_decimal::Decimal;
use rustok_channel_ports::{
    ChannelReferenceConnection, ChannelReferenceReadPort, ChannelWriteReferencePort,
};
use rustok_core::events::TransactionalEventBus;
use rustok_core::events::ValidateEvent;
use rustok_events::DomainEvent;

use async_trait::async_trait;
use rustok_commerce_foundation::CommerceError as PricingError;
use rustok_product::CommerceError as ProductError;
use rustok_product::StorefrontProductListPrice;
use rustok_product::ports::pricing::{
    CatalogBasePriceSnapshot, InitialPrice, MAX_STOREFRONT_BASE_PRICE_SKUS, PricingConnection,
    ProductPricingPort,
};
use sea_orm::{
    ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

use crate::entities::price;
use crate::services::bootstrap::{BootstrapService, catalog_base_scope};

const PRIMARY_CATALOG_CURRENCY_CODE: &str = "USD";

/// Product Admin treats the first catalog base price as its primary display/edit row.
/// Database row order is undefined, so return a deterministic order with USD first.
fn sort_catalog_base_prices(models: &mut [price::Model]) {
    models.sort_by(|left, right| {
        let left_is_secondary = !left
            .currency_code
            .eq_ignore_ascii_case(PRIMARY_CATALOG_CURRENCY_CODE);
        let right_is_secondary = !right
            .currency_code
            .eq_ignore_ascii_case(PRIMARY_CATALOG_CURRENCY_CODE);

        left.variant_id
            .cmp(&right.variant_id)
            .then_with(|| left_is_secondary.cmp(&right_is_secondary))
            .then_with(|| left.currency_code.cmp(&right.currency_code))
    });
}

fn price_event_amount(amount: Decimal, currency: &str) -> Result<i64, ProductError> {
    crate::services::pricing::types::validate_price_precision(amount, None, currency)
        .map_err(map_catalog_scope_error)?;
    rustok_core::money::to_minor_units_exact(amount, currency).map_err(|_| {
        ProductError::Validation(
            "Price amount cannot be represented exactly in currency minor units".to_owned(),
        )
    })
}

fn price_event_predecessor(saved: &price::Model) -> Result<i64, ProductError> {
    let currency = saved.currency_code.trim().to_ascii_uppercase();
    if saved.currency_code != currency {
        return Err(ProductError::Conflict(
            "Stored base price currency is not canonical".to_owned(),
        ));
    }
    price_event_amount(saved.amount, &currency)
}

fn price_event_successor(
    saved: &price::Model,
    authored: &InitialPrice,
) -> Result<i64, ProductError> {
    let currency = authored.currency_code.trim().to_ascii_uppercase();
    if saved.currency_code != currency
        || saved.amount != authored.amount
        || saved.compare_at_amount != authored.compare_at_amount
    {
        return Err(ProductError::Validation(
            "Persisted price differs from the authored price".to_owned(),
        ));
    }
    validate_catalog_price_precision(std::slice::from_ref(authored))?;
    price_event_amount(saved.amount, &saved.currency_code)
}

fn map_catalog_scope_error(error: PricingError) -> ProductError {
    match error {
        PricingError::Database(error) => ProductError::Database(error),
        PricingError::VariantNotFound(id) => ProductError::VariantNotFound(id),
        PricingError::Validation(message) | PricingError::InvalidPrice(message) => {
            ProductError::Validation(message)
        }
        error => ProductError::Core(error.into()),
    }
}

/// Reject invalid authored money as a domain refusal before bootstrap can
/// turn it into a storage error. The bootstrap independently checks the same
/// owner rule for its direct callers.
fn validate_catalog_price_precision(prices: &[InitialPrice]) -> Result<(), ProductError> {
    for price in prices {
        crate::services::pricing::types::validate_price_precision(
            price.amount,
            price.compare_at_amount,
            &price.currency_code,
        )
        .map_err(map_catalog_scope_error)?;
    }
    Ok(())
}

fn canonicalize_initial_price_channel_scope(
    price: &mut InitialPrice,
    channel_scope: Option<(Uuid, String)>,
) {
    price.channel_id = channel_scope.as_ref().map(|(channel_id, _)| *channel_id);
    price.channel_slug = channel_scope.map(|(_, channel_slug)| channel_slug);
}

/// Adapter providing ProductPricingPort backed by the native Pricing database.
pub struct PricingProductPricingPortAdapter {
    _db: DatabaseConnection,
    channel_reference_read: Option<Arc<dyn ChannelReferenceReadPort>>,
    channel_write_reference: Option<Arc<dyn ChannelWriteReferencePort>>,
    event_bus: TransactionalEventBus,
}

impl PricingProductPricingPortAdapter {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            _db: db,
            channel_reference_read: None,
            channel_write_reference: None,
            event_bus,
        }
    }

    pub fn with_channel_reference_read(mut self, owner: Arc<dyn ChannelReferenceReadPort>) -> Self {
        self.channel_reference_read = Some(owner);
        self
    }

    pub fn with_channel_runtime(mut self, runtime: Option<crate::PricingChannelRuntime>) -> Self {
        let runtime = runtime.unwrap_or_default();
        self.channel_reference_read = runtime.reference_read();
        self.channel_write_reference = runtime.write_reference();
        self
    }

    async fn publish_price_updated_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        product_id: Uuid,
        currency: String,
        old_amount: Option<i64>,
        new_amount: i64,
    ) -> Result<(), ProductError> {
        let event = DomainEvent::PriceUpdated {
            variant_id,
            product_id,
            currency,
            old_amount,
            new_amount,
        };
        event
            .validate()
            .map_err(|error| ProductError::Validation(format!("Invalid price event: {error}")))?;
        let _event_id = self
            .event_bus
            .publish_in_tx_with_envelope_id(txn, tenant_id, Some(actor_id), event)
            .await?;
        Ok(())
    }
}

#[async_trait]
impl ProductPricingPort for PricingProductPricingPortAdapter {
    async fn create_initial_prices_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        mut prices: Vec<InitialPrice>,
    ) -> Result<(), ProductError> {
        let mut variant_products = HashMap::new();
        let mut identities = HashSet::new();
        for price in &mut prices {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                variant_products.entry(price.variant_id)
            {
                let variant_product_id =
                    crate::services::pricing::scope::load_variant_for_update_in_tx(
                        txn,
                        tenant_id,
                        price.variant_id,
                    )
                    .await
                    .map_err(map_catalog_scope_error)?;
                entry.insert(variant_product_id);
            }
            let channel_scope = crate::services::pricing::scope::resolve_channel_scope_in_tx(
                self.channel_write_reference.as_deref(),
                txn,
                tenant_id,
                price.channel_id,
                price.channel_slug.as_deref(),
            )
            .await
            .map_err(map_catalog_scope_error)?;
            canonicalize_initial_price_channel_scope(price, channel_scope);
            let identity = (
                price.variant_id,
                price.channel_id,
                price.currency_code.trim().to_ascii_uppercase(),
            );
            if !identities.insert(identity) {
                return Err(ProductError::Validation(
                    "Duplicate initial price for the same variant, channel and currency".to_owned(),
                ));
            }
        }

        validate_catalog_price_precision(&prices)?;
        let authored_prices = prices.clone();
        BootstrapService::create_initial_prices_in_tx(txn, prices)
            .await
            .map_err(ProductError::from)?;

        if authored_prices.is_empty() {
            return Ok(());
        }

        let variant_ids = variant_products.keys().copied().collect::<Vec<_>>();
        let mut saved_prices = BootstrapService::load_prices_for_variants(txn, &variant_ids)
            .await
            .map_err(ProductError::from)?;
        saved_prices.sort_by(|left, right| {
            left.variant_id
                .cmp(&right.variant_id)
                .then_with(|| left.channel_id.cmp(&right.channel_id))
                .then_with(|| left.channel_slug.cmp(&right.channel_slug))
                .then_with(|| left.currency_code.cmp(&right.currency_code))
        });
        if saved_prices.len() != authored_prices.len() {
            return Err(ProductError::Conflict(
                "Persisted initial prices could not be matched to their inputs".to_owned(),
            ));
        }

        let mut seen = HashSet::new();
        for saved in saved_prices {
            if saved.price_list_id.is_some()
                || saved.region_id.is_some()
                || saved.min_quantity.is_some()
                || saved.max_quantity.is_some()
            {
                return Err(ProductError::Conflict(
                    "Unexpected contextual price found during initial price verification"
                        .to_owned(),
                ));
            }
            let authored = authored_prices
                .iter()
                .find(|candidate| {
                    candidate.variant_id == saved.variant_id
                        && candidate.channel_id == saved.channel_id
                        && candidate.channel_slug.as_deref() == saved.channel_slug.as_deref()
                        && candidate
                            .currency_code
                            .trim()
                            .eq_ignore_ascii_case(&saved.currency_code)
                })
                .ok_or_else(|| {
                    ProductError::Conflict(
                        "Persisted initial price identity differs from its input".to_owned(),
                    )
                })?;
            let identity = (
                saved.variant_id,
                saved.channel_id,
                saved.channel_slug.clone(),
                saved.currency_code.clone(),
            );
            if !seen.insert(identity) {
                return Err(ProductError::Conflict(
                    "Persisted initial price identity is ambiguous".to_owned(),
                ));
            }
            let product_id = variant_products
                .get(&saved.variant_id)
                .copied()
                .ok_or_else(|| {
                    ProductError::Conflict(
                        "Initial price variant lost its tenant-owned Product binding".to_owned(),
                    )
                })?;
            let new_amount = price_event_successor(&saved, authored)?;
            self.publish_price_updated_in_tx(
                txn,
                tenant_id,
                actor_id,
                saved.variant_id,
                product_id,
                saved.currency_code,
                None,
                new_amount,
            )
            .await?;
        }

        if seen.len() != authored_prices.len() {
            return Err(ProductError::Conflict(
                "Not every initial price produced a persisted successor".to_owned(),
            ));
        }
        Ok(())
    }

    async fn replace_catalog_base_prices_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        prices: Vec<InitialPrice>,
    ) -> Result<(), ProductError> {
        let variant_product_id = crate::services::pricing::scope::load_variant_for_update_in_tx(
            txn, tenant_id, variant_id,
        )
        .await
        .map_err(map_catalog_scope_error)?;
        if prices.iter().any(|price| {
            price.variant_id != variant_id
                || price.channel_id.is_some()
                || price.channel_slug.is_some()
        }) {
            return Err(ProductError::Validation(
                "Catalog base-price replacement accepts only unscoped prices for its Variant"
                    .to_owned(),
            ));
        }
        validate_catalog_price_precision(&prices)?;

        let mut old_amounts = HashMap::new();
        if !prices.is_empty() {
            let existing =
                BootstrapService::load_catalog_base_prices_for_variants(txn, &[variant_id])
                    .await
                    .map_err(ProductError::from)?;
            for saved in existing {
                let currency = saved.currency_code.clone();
                let amount = price_event_predecessor(&saved)?;
                if old_amounts.insert(currency, amount).is_some() {
                    return Err(ProductError::Conflict(
                        "Ambiguous stored base prices prevent catalog replacement".to_owned(),
                    ));
                }
            }
        }

        let mut authored_by_currency = HashMap::new();
        for authored in prices.iter().cloned() {
            let currency = authored.currency_code.trim().to_ascii_uppercase();
            if authored_by_currency.insert(currency, authored).is_some() {
                return Err(ProductError::Validation(
                    "Duplicate catalog base-price currency".to_owned(),
                ));
            }
        }

        BootstrapService::replace_catalog_base_prices_in_tx(txn, variant_id, prices)
            .await
            .map_err(ProductError::from)?;

        let mut saved_prices =
            BootstrapService::load_catalog_base_prices_for_variants(txn, &[variant_id])
                .await
                .map_err(ProductError::from)?;
        saved_prices.sort_by(|left, right| left.currency_code.cmp(&right.currency_code));
        if saved_prices.len() != authored_by_currency.len() {
            return Err(ProductError::Conflict(
                "Persisted catalog base prices could not be matched to their inputs".to_owned(),
            ));
        }

        for saved in saved_prices {
            let currency = saved.currency_code.clone();
            let authored = authored_by_currency.remove(&currency).ok_or_else(|| {
                ProductError::Conflict(
                    "Persisted catalog base-price currency differs from its input".to_owned(),
                )
            })?;
            let new_amount = price_event_successor(&saved, &authored)?;
            let old_amount = old_amounts.remove(&currency);
            self.publish_price_updated_in_tx(
                txn,
                tenant_id,
                actor_id,
                variant_id,
                variant_product_id,
                currency,
                old_amount,
                new_amount,
            )
            .await?;
        }

        if !authored_by_currency.is_empty() {
            return Err(ProductError::Conflict(
                "Not every catalog base price produced a persisted successor".to_owned(),
            ));
        }
        Ok(())
    }

    async fn delete_prices_for_variants_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<(), rustok_product::CommerceError> {
        let mut validated_variants = HashSet::new();
        for variant_id in variant_ids {
            if validated_variants.insert(*variant_id) {
                crate::services::pricing::scope::load_variant_for_update_in_tx(
                    txn,
                    tenant_id,
                    *variant_id,
                )
                .await
                .map_err(map_catalog_scope_error)?;
            }
        }
        BootstrapService::delete_prices_for_variants_in_tx(txn, variant_ids)
            .await
            .map_err(rustok_product::CommerceError::from)
    }

    async fn load_catalog_base_prices_for_variants(
        &self,
        conn: PricingConnection<'_>,
        variant_ids: &[Uuid],
    ) -> Result<Vec<CatalogBasePriceSnapshot>, rustok_product::CommerceError> {
        if variant_ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut models = match conn {
            PricingConnection::Connection(c) => {
                price::Entity::find()
                    .filter(price::Column::VariantId.is_in(variant_ids.iter().copied()))
                    .filter(catalog_base_scope())
                    .all(c)
                    .await?
            }
            PricingConnection::Transaction(tx) => {
                price::Entity::find()
                    .filter(price::Column::VariantId.is_in(variant_ids.iter().copied()))
                    .filter(catalog_base_scope())
                    .all(tx)
                    .await?
            }
        };

        sort_catalog_base_prices(&mut models);

        Ok(models
            .into_iter()
            .map(|model| CatalogBasePriceSnapshot {
                id: model.id,
                variant_id: model.variant_id,
                currency_code: model.currency_code,
                amount: model.amount,
                compare_at_amount: model.compare_at_amount,
            })
            .collect())
    }

    async fn load_storefront_variant_base_prices_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        product_id: Uuid,
        variant_ids: &[Uuid],
        public_channel_slug: Option<&str>,
    ) -> Result<Vec<CatalogBasePriceSnapshot>, ProductError> {
        let requested: HashMap<_, _> = variant_ids.iter().map(|&sku| (sku, product_id)).collect();
        if product_id.is_nil() || requested.len() != variant_ids.len() {
            return Err(ProductError::Validation(
                "Invalid storefront SKU base price scope".into(),
            ));
        }
        self.load_storefront_base_prices_batch_in_tx(
            txn,
            tenant_id,
            &requested,
            public_channel_slug,
        )
        .await
    }

    async fn load_storefront_base_prices_batch_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_to_product: &HashMap<Uuid, Uuid>,
        public_channel_slug: Option<&str>,
    ) -> Result<Vec<CatalogBasePriceSnapshot>, ProductError> {
        use rustok_product::services::catalog_references::find_variant_references_in_conn;

        if tenant_id.is_nil()
            || variant_to_product.len() > MAX_STOREFRONT_BASE_PRICE_SKUS
            || variant_to_product
                .iter()
                .any(|(sku, product)| sku.is_nil() || product.is_nil())
        {
            return Err(ProductError::Validation(
                "Invalid storefront SKU base price scope".into(),
            ));
        }
        if variant_to_product.is_empty() {
            return Ok(Vec::new());
        }
        let variant_ids: Vec<_> = variant_to_product.keys().copied().collect();
        let references = find_variant_references_in_conn(txn, tenant_id, &variant_ids).await?;
        let mut observed = HashSet::new();
        if references.len() != variant_ids.len()
            || references.iter().any(|sku| {
                sku.tenant_id != tenant_id
                    || variant_to_product.get(&sku.variant_id) != Some(&sku.product_id)
                    || !observed.insert(sku.variant_id)
            })
        {
            return Err(ProductError::Conflict(
                "Storefront SKU Pricing ownership could not be verified".into(),
            ));
        }

        let channel = if let Some(slug) = public_channel_slug {
            Some(
                crate::services::pricing::scope::resolve_channel_identity(
                    self.channel_reference_read.as_deref(),
                    ChannelReferenceConnection::Transaction(txn),
                    tenant_id,
                    None,
                    Some(slug),
                )
                .await
                .map_err(map_catalog_scope_error)?
                .ok_or_else(|| {
                    ProductError::Validation("Invalid storefront Pricing channel".into())
                })?,
            )
        } else {
            None
        };

        // INVARIANT: every requested SKU and its parent were proved tenant-scoped
        // above in the same caller-owned transaction; prices have no tenant column.
        let row_limit = variant_ids.len() * rustok_product::dto::MAX_VARIANT_PRICE_ROWS;
        let prices = price::Entity::find()
            .filter(price::Column::VariantId.is_in(variant_ids.iter().copied()))
            .filter(price::Column::PriceListId.is_null())
            .filter(price::Column::RegionId.is_null())
            .filter(price::Column::MinQuantity.is_null())
            .filter(price::Column::MaxQuantity.is_null())
            .limit((row_limit + 1) as u64)
            .all(txn)
            .await?;
        if prices.len() > row_limit {
            return Err(ProductError::Conflict(
                "Storefront SKU Pricing exceeds its read bound".into(),
            ));
        }
        // A large SKU must not borrow unused capacity from another SKU in the batch.
        let mut counts = HashMap::<Uuid, usize>::new();
        for row in &prices {
            let count = counts.entry(row.variant_id).or_default();
            *count += 1;
            if *count > rustok_product::dto::MAX_VARIANT_PRICE_ROWS {
                return Err(ProductError::Conflict(
                    "Storefront SKU Pricing exceeds its read bound".into(),
                ));
            }
        }
        select_storefront_variant_base_price_rows(
            &prices,
            channel
                .as_ref()
                .map(|channel| (channel.id, channel.slug.as_str())),
        )
    }

    async fn load_storefront_list_prices(
        &self,
        conn: PricingConnection<'_>,
        variant_to_product: &HashMap<Uuid, Uuid>,
        variant_ids: &[Uuid],
        currency_code: Option<&str>,
        public_channel_slug: Option<&str>,
    ) -> Result<HashMap<Uuid, StorefrontProductListPrice>, rustok_product::CommerceError> {
        if variant_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let prices = match conn {
            PricingConnection::Connection(c) => {
                price::Entity::find()
                    .filter(price::Column::VariantId.is_in(variant_ids.iter().copied()))
                    .all(c)
                    .await?
            }
            PricingConnection::Transaction(tx) => {
                price::Entity::find()
                    .filter(price::Column::VariantId.is_in(variant_ids.iter().copied()))
                    .all(tx)
                    .await?
            }
        };

        // Product supplies a tenant-filtered Variant set. Resolve its channel
        // on the same connection/snapshot before admitting any scoped price.
        let channel = if let Some(slug) = public_channel_slug
            && prices
                .iter()
                .any(|price| price.channel_id.is_some() || price.channel_slug.is_some())
        {
            resolve_storefront_list_channel(
                self.channel_reference_read.as_deref(),
                conn,
                variant_ids[0],
                slug,
            )
            .await?
        } else {
            None
        };
        Ok(project_storefront_list_prices(
            &prices,
            variant_to_product,
            currency_code,
            channel
                .as_ref()
                .map(|channel| (channel.id, channel.slug.as_str())),
        ))
    }
}

async fn resolve_storefront_list_channel(
    owner: Option<&dyn ChannelReferenceReadPort>,
    conn: PricingConnection<'_>,
    variant_id: Uuid,
    slug: &str,
) -> Result<Option<rustok_channel_ports::ChannelIdentity>, ProductError> {
    use rustok_product::services::catalog_references::variant_tenant_in_conn;

    let (tenant_id, view) = match conn {
        PricingConnection::Connection(db) => (
            variant_tenant_in_conn(db, variant_id).await?,
            ChannelReferenceConnection::Connection(db),
        ),
        PricingConnection::Transaction(txn) => (
            variant_tenant_in_conn(txn, variant_id).await?,
            ChannelReferenceConnection::Transaction(txn),
        ),
    };
    let tenant_id = tenant_id.ok_or(ProductError::VariantNotFound(variant_id))?;
    crate::services::pricing::scope::resolve_channel_identity(
        owner,
        view,
        tenant_id,
        None,
        Some(slug),
    )
    .await
    .map_err(map_catalog_scope_error)
}

pub(crate) fn project_storefront_list_prices(
    prices: &[price::Model],
    variant_to_product: &HashMap<Uuid, Uuid>,
    currency_code: Option<&str>,
    public_channel: Option<(Uuid, &str)>,
) -> HashMap<Uuid, StorefrontProductListPrice> {
    project_storefront_base_prices(prices, currency_code, public_channel, |variant_id| {
        variant_to_product.get(&variant_id).copied()
    })
}

/// Group by product for card minima or by SKU for Index candidates. Both reads
/// apply the same channel-over-unscoped precedence before comparing amounts.
pub(crate) fn project_storefront_base_prices(
    prices: &[price::Model],
    currency_code: Option<&str>,
    public_channel: Option<(Uuid, &str)>,
    group_for_variant: impl Fn(Uuid) -> Option<Uuid>,
) -> HashMap<Uuid, StorefrontProductListPrice> {
    let mut candidates_by_group = HashMap::<Uuid, Vec<&price::Model>>::new();
    for price in prices {
        if !is_storefront_list_price_candidate(price) {
            continue;
        }
        let Some(group_id) = group_for_variant(price.variant_id) else {
            continue;
        };
        candidates_by_group.entry(group_id).or_default().push(price);
    }

    let mut result = HashMap::new();
    for (group_id, candidates) in candidates_by_group {
        if let Some(price) = select_storefront_list_price(candidates, currency_code, public_channel)
        {
            let on_sale = price
                .compare_at_amount
                .is_some_and(|compare_at| compare_at > price.amount);
            result.insert(
                group_id,
                StorefrontProductListPrice {
                    currency_code: price.currency_code.to_ascii_uppercase(),
                    amount: price.amount,
                    compare_at_amount: price.compare_at_amount,
                    on_sale,
                },
            );
        }
    }

    result
}

/// Unlike a card minimum, retain every selected currency on every SKU. Do
/// not resolve a duplicate candidate by choosing the cheapest corrupted row.
fn select_storefront_variant_base_price_rows(
    prices: &[price::Model],
    channel: Option<(Uuid, &str)>,
) -> Result<Vec<CatalogBasePriceSnapshot>, ProductError> {
    let candidates = prices
        .iter()
        .filter(|price| is_storefront_list_price_candidate(price))
        .collect();
    let selected = select_storefront_list_price_candidates(candidates, channel);
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(selected.len());
    for model in selected {
        if !seen.insert((model.variant_id, model.currency_code.to_ascii_uppercase())) {
            return Err(ProductError::Conflict(
                "Ambiguous storefront SKU base price".into(),
            ));
        }
        crate::services::pricing::types::validate_price_precision(
            model.amount,
            model.compare_at_amount,
            &model.currency_code,
        )
        .map_err(map_catalog_scope_error)?;
        result.push(CatalogBasePriceSnapshot {
            id: model.id,
            variant_id: model.variant_id,
            currency_code: model.currency_code.clone(),
            amount: model.amount,
            compare_at_amount: model.compare_at_amount,
        });
    }
    result.sort_by(|left, right| {
        left.variant_id
            .cmp(&right.variant_id)
            .then_with(|| left.currency_code.cmp(&right.currency_code))
    });
    Ok(result)
}

fn is_storefront_list_price_candidate(price: &price::Model) -> bool {
    price.price_list_id.is_none()
        && price.region_id.is_none()
        && price.min_quantity.is_none()
        && price.max_quantity.is_none()
}

fn select_storefront_list_price<'a>(
    candidates: Vec<&'a price::Model>,
    currency_code: Option<&str>,
    public_channel: Option<(Uuid, &str)>,
) -> Option<&'a price::Model> {
    let candidates = candidates
        .into_iter()
        .filter(|price| {
            currency_code.is_none_or(|code| price.currency_code.eq_ignore_ascii_case(code))
        })
        .collect::<Vec<_>>();
    let candidates = select_storefront_list_price_candidates(candidates, public_channel);
    if candidates.is_empty() {
        return None;
    }

    // Currency is a comparison dimension, not display metadata. Without an
    // explicit currency, a single "from" price is meaningful only when every
    // eligible row uses the same currency.
    if currency_code.is_none() {
        let currencies = candidates
            .iter()
            .map(|price| price.currency_code.to_ascii_uppercase())
            .collect::<HashSet<_>>();
        if currencies.len() != 1 {
            return None;
        }
    }

    candidates.into_iter().min_by(|left, right| {
        left.amount
            .cmp(&right.amount)
            .then_with(|| left.variant_id.cmp(&right.variant_id))
            .then_with(|| left.id.cmp(&right.id))
    })
}

fn select_storefront_list_price_candidates<'a>(
    candidates: Vec<&'a price::Model>,
    public_channel: Option<(Uuid, &str)>,
) -> Vec<&'a price::Model> {
    let matches_channel = |price: &price::Model| {
        public_channel.is_some_and(|(channel_id, channel_slug)| {
            (price.channel_id.is_some() || price.channel_slug.is_some())
                && price.channel_id.is_none_or(|id| id == channel_id)
                && price
                    .channel_slug
                    .as_deref()
                    .is_none_or(|slug| slug.eq_ignore_ascii_case(channel_slug))
        })
    };
    // Channel precedence belongs to an individual SKU and currency, not the
    // entire product. A scoped price must not hide another SKU's base price
    // or a base price in a different currency.
    let scoped_keys: HashSet<_> = candidates
        .iter()
        .filter(|price| matches_channel(price))
        .map(|price| (price.variant_id, price.currency_code.to_ascii_uppercase()))
        .collect();

    candidates
        .into_iter()
        .filter(|price| {
            matches_channel(price)
                || (price.channel_id.is_none()
                    && price.channel_slug.is_none()
                    && !scoped_keys
                        .contains(&(price.variant_id, price.currency_code.to_ascii_uppercase())))
        })
        .collect()
}

/// Creates an in-process adapter implementing `ProductPricingPort`.
pub fn in_process_product_pricing_port(
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    channel: Option<crate::PricingChannelRuntime>,
) -> Arc<dyn ProductPricingPort> {
    Arc::new(PricingProductPricingPortAdapter::new(db, event_bus).with_channel_runtime(channel))
}

#[cfg(test)]
mod tests;
