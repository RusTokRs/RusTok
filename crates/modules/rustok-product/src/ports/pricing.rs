//! Product-owned port boundary for pricing collaboration.
//!
//! Provides transport-neutral and persistence-neutral contracts for variant price
//! authoring, transactional cleanup, and storefront/catalog price projections.
//! No Pricing tables or SeaORM entities are imported here.

use async_trait::async_trait;
use rust_decimal::Decimal;
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use std::collections::HashMap;
use uuid::Uuid;

use crate::{CommerceError, StorefrontProductListPrice};

/// Initial price input for variant bootstrapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitialPrice {
    pub variant_id: Uuid,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub currency_code: String,
    pub amount: Decimal,
    pub compare_at_amount: Option<Decimal>,
}

/// Bounded snapshot of a base price for catalog projections. The calling
/// operation defines whether the row is unscoped or channel-selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogBasePriceSnapshot {
    pub id: Uuid,
    pub variant_id: Uuid,
    pub currency_code: String,
    pub amount: Decimal,
    pub compare_at_amount: Option<Decimal>,
}

/// Maximum number of SKU/parent pairs in one base Pricing lookup.
pub const MAX_STOREFRONT_BASE_PRICE_SKUS: usize = crate::dto::MAX_PRODUCT_VARIANTS as usize;

/// Either an open transaction or a database connection pool.
#[derive(Copy, Clone)]
pub enum PricingConnection<'a> {
    Connection(&'a DatabaseConnection),
    Transaction(&'a DatabaseTransaction),
}

impl<'a> From<&'a DatabaseConnection> for PricingConnection<'a> {
    fn from(c: &'a DatabaseConnection) -> Self {
        PricingConnection::Connection(c)
    }
}

impl<'a> From<&'a DatabaseTransaction> for PricingConnection<'a> {
    fn from(tx: &'a DatabaseTransaction) -> Self {
        PricingConnection::Transaction(tx)
    }
}

pub trait AsPricingConnection {
    fn as_pricing_connection(&self) -> PricingConnection<'_>;
}

impl AsPricingConnection for DatabaseConnection {
    fn as_pricing_connection(&self) -> PricingConnection<'_> {
        PricingConnection::Connection(self)
    }
}

impl AsPricingConnection for DatabaseTransaction {
    fn as_pricing_connection(&self) -> PricingConnection<'_> {
        PricingConnection::Transaction(self)
    }
}

impl AsPricingConnection for crate::services::write_transaction::ProductWriteTransaction {
    fn as_pricing_connection(&self) -> PricingConnection<'_> {
        PricingConnection::Transaction(self)
    }
}

/// Transactional and projection port for variant prices.
#[async_trait]
pub trait ProductPricingPort: Send + Sync {
    /// Validates tenant-owned channel scopes and authors initial prices in the active
    /// product write transaction.
    /// The actor is preserved in each Pricing-owned PriceUpdated outbox envelope.
    async fn create_initial_prices_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        prices: Vec<InitialPrice>,
    ) -> Result<(), CommerceError>;

    /// Replaces tenant-owned variant unscoped base prices in the active product write transaction.
    /// The actor is preserved in each Pricing-owned PriceUpdated outbox envelope.
    async fn replace_catalog_base_prices_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        prices: Vec<InitialPrice>,
    ) -> Result<(), CommerceError>;

    /// Deletes all prices for the specified tenant-owned variants in the active product write transaction.
    async fn delete_prices_for_variants_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<(), CommerceError>;

    /// Loads unscoped base prices for variants for admin or storefront catalog detail projections.
    /// Return only requested variant IDs, with distinct nonnil price IDs and at most one base
    /// row per SKU/currency. No base price for a requested SKU is a legitimate empty result.
    async fn load_catalog_base_prices_for_variants(
        &self,
        conn: PricingConnection<'_>,
        variant_ids: &[Uuid],
    ) -> Result<Vec<CatalogBasePriceSnapshot>, CommerceError>;

    /// Read all eligible channel-selected base currencies per exact SKU, in the
    /// caller's transaction. The owner proves tenant/parent and channel identity;
    /// exact channel rows shadow neutral rows only for the same SKU/currency.
    /// Price-list, region and quantity tiers are excluded. No price is a
    /// legitimate absence; an unavailable capability is not an empty result.
    async fn load_storefront_variant_base_prices_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _product_id: Uuid,
        _variant_ids: &[Uuid],
        _public_channel_slug: Option<&str>,
    ) -> Result<Vec<CatalogBasePriceSnapshot>, CommerceError> {
        Err(rustok_core::error::Error::External(
            "Transaction-bound storefront SKU Pricing is unavailable".into(),
        )
        .into())
    }

    /// Batched form of the exact SKU base-price read. Every SKU is paired
    /// with its expected Product; the owner must prove both in this transaction.
    /// Providers without a native batch can reuse their established single-Product read.
    async fn load_storefront_base_prices_batch_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_to_product: &HashMap<Uuid, Uuid>,
        public_channel_slug: Option<&str>,
    ) -> Result<Vec<CatalogBasePriceSnapshot>, CommerceError> {
        if tenant_id.is_nil()
            || variant_to_product.len() > MAX_STOREFRONT_BASE_PRICE_SKUS
            || variant_to_product
                .iter()
                .any(|(sku, product)| sku.is_nil() || product.is_nil())
        {
            return Err(CommerceError::Validation(
                "Invalid storefront SKU base price scope".into(),
            ));
        }
        let mut products = std::collections::BTreeMap::<Uuid, Vec<Uuid>>::new();
        for (&sku, &product) in variant_to_product {
            products.entry(product).or_default().push(sku);
        }
        let mut prices = Vec::new();
        for (product, skus) in products {
            let rows = self
                .load_storefront_variant_base_prices_in_tx(
                    txn,
                    tenant_id,
                    product,
                    &skus,
                    public_channel_slug,
                )
                .await?;
            if rows
                .iter()
                .any(|row| variant_to_product.get(&row.variant_id) != Some(&product))
            {
                return Err(CommerceError::Conflict(
                    "Storefront Pricing returned an unrelated SKU".into(),
                ));
            }
            prices.extend(rows);
        }
        Ok(prices)
    }

    /// Resolves storefront minimum "from" prices for a product listing.
    ///
    /// Channel-scoped rows are eligible only for an exact channel match. For
    /// each SKU and currency, unscoped rows are the only fallback. The minimum
    /// is selected across those eligible SKU prices, with stable SKU/price ID
    /// ordering for ties. Without a requested currency, a price is returned
    /// only if the eligible rows use one currency. Return only mapped Product identities
    /// and honor an explicit requested currency; an absent summary is legitimate.
    async fn load_storefront_list_prices(
        &self,
        conn: PricingConnection<'_>,
        variant_to_product: &HashMap<Uuid, Uuid>,
        variant_ids: &[Uuid],
        currency_code: Option<&str>,
        public_channel_slug: Option<&str>,
    ) -> Result<HashMap<Uuid, StorefrontProductListPrice>, CommerceError>;
}
