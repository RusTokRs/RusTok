//! Product-owned port boundary for pricing collaboration.
//!
//! Caller-owned native handles are generic; there is no database driver, owner
//! runtime, or distributed transaction claim in this package. Implementations
//! must preserve the caller transaction and fail closed on missing authority.

use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

use crate::{
    ProductCatalogReadPort, ProductCatalogReadProfile, ProductVariantIdentityReadPort,
    ProductVariantParentReference, StorefrontProductListPrice,
};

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
pub const MAX_STOREFRONT_BASE_PRICE_SKUS: usize = crate::dto::MAX_PRODUCT_VARIANTS;

/// A caller-owned read handle. A borrowed transaction sees the caller's uncommitted writes.
pub enum PricingConnection<'a, C, T> {
    Connection(&'a C),
    Transaction(&'a T),
}
impl<C, T> Copy for PricingConnection<'_, C, T> {}
impl<C, T> Clone for PricingConnection<'_, C, T> {
    fn clone(&self) -> Self {
        *self
    }
}

/// Collaboration failures preserve typed owner/domain outcomes. Concrete storage
/// and platform failures are supplied by the selected native host, not this crate.
#[derive(Debug, thiserror::Error)]
pub enum ProductPricingFailure<D, E> {
    #[error("Pricing storage error: {0}")]
    Database(#[from] D),
    #[error("Product variant not found: {0}")]
    VariantNotFound(Uuid),
    #[error("Pricing validation error: {0}")]
    Validation(String),
    #[error("Pricing state conflict: {0}")]
    Conflict(String),
    #[error("Pricing operation capability is unavailable")]
    Unavailable,
    #[error("Pricing core operation failed: {0}")]
    Core(E),
}

/// Product-owned structural SKU authority for Pricing. Both operations borrow
/// the existing transaction, preserve the Product parent-before-Variant lock
/// order, and return only exact tenant-owned Variant/parent identities.
#[async_trait]
pub trait ProductVariantPricingReferencePort: Send + Sync {
    type Transaction: Sync;
    type StorageError: Send;

    async fn read_variant_parents_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<Vec<ProductVariantParentReference>, Self::StorageError>;

    async fn lock_variant_for_pricing_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<ProductVariantParentReference>, Self::StorageError>;
}

/// Exact identity of the last unscoped Pricing event in a successfully admitted
/// SKU price command. Contextual price changes must not advance the catalog revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProductCatalogPriceRevision {
    pub tenant_id: Uuid,
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub price_event_id: Uuid,
    pub actor_id: Uuid,
}

/// Product-owned participant in a co-located Pricing transaction. The caller
/// has already locked and proved the SKU via its selected Product reference
/// capability and staged the exact PriceUpdated envelope in this transaction.
/// The owner advances the SKU revision and records the corresponding Index
/// refresh cause atomically. It must not commit, publish a substitute event,
/// or replace the caller transaction. Failure aborts the entire price command.
#[async_trait]
pub trait ProductCatalogPriceRevisionPort: Send + Sync {
    type Transaction: Sync;
    type DatabaseError: Send;
    type CoreError: Send;

    async fn record_base_price_change_in_tx(
        &self,
        txn: &Self::Transaction,
        change: ProductCatalogPriceRevision,
    ) -> Result<(), ProductPricingFailure<Self::DatabaseError, Self::CoreError>>;
}

/// Narrow, host-selected Product authority consumed by Pricing, not the
/// Product owner runtime. A remote catalog/identity reader never implicitly
/// supplies local native transaction participants. No handle or error type
/// is chosen by the public package.
pub struct ProductPricingReadBindings<T: Sync, D: Send, E: Send> {
    catalog: Arc<dyn ProductCatalogReadPort>,
    identities: Option<Arc<dyn ProductVariantIdentityReadPort>>,
    reference:
        Option<Arc<dyn ProductVariantPricingReferencePort<Transaction = T, StorageError = D>>>,
    revision: Option<
        Arc<dyn ProductCatalogPriceRevisionPort<Transaction = T, DatabaseError = D, CoreError = E>>,
    >,
    profile: ProductCatalogReadProfile,
}

impl<T: Sync, D: Send, E: Send> Clone for ProductPricingReadBindings<T, D, E> {
    fn clone(&self) -> Self {
        Self {
            catalog: self.catalog.clone(),
            identities: self.identities.clone(),
            reference: self.reference.clone(),
            revision: self.revision.clone(),
            profile: self.profile,
        }
    }
}

impl<T: Sync, D: Send, E: Send> ProductPricingReadBindings<T, D, E> {
    pub fn new(
        catalog: Arc<dyn ProductCatalogReadPort>,
        profile: ProductCatalogReadProfile,
    ) -> Self {
        Self {
            catalog,
            identities: None,
            reference: None,
            revision: None,
            profile,
        }
    }

    pub fn external(catalog: Arc<dyn ProductCatalogReadPort>) -> Self {
        Self::new(catalog, ProductCatalogReadProfile::External)
    }

    pub fn with_variant_identity_read_port(
        mut self,
        identities: Arc<dyn ProductVariantIdentityReadPort>,
    ) -> Self {
        self.identities = Some(identities);
        self
    }

    pub fn with_native_participants(
        mut self,
        reference: Option<
            Arc<dyn ProductVariantPricingReferencePort<Transaction = T, StorageError = D>>,
        >,
        revision: Option<
            Arc<
                dyn ProductCatalogPriceRevisionPort<
                        Transaction = T,
                        DatabaseError = D,
                        CoreError = E,
                    >,
            >,
        >,
    ) -> Self {
        self.reference = reference;
        self.revision = revision;
        self
    }

    pub const fn profile(&self) -> ProductCatalogReadProfile {
        self.profile
    }

    pub fn read_port(&self) -> Arc<dyn ProductCatalogReadPort> {
        self.catalog.clone()
    }

    pub fn variant_identity_read_port(&self) -> Option<Arc<dyn ProductVariantIdentityReadPort>> {
        self.identities.clone()
    }

    pub fn variant_pricing_reference_port(
        &self,
    ) -> Option<Arc<dyn ProductVariantPricingReferencePort<Transaction = T, StorageError = D>>>
    {
        self.reference.clone()
    }

    pub fn catalog_price_revision_port(
        &self,
    ) -> Option<
        Arc<dyn ProductCatalogPriceRevisionPort<Transaction = T, DatabaseError = D, CoreError = E>>,
    > {
        self.revision.clone()
    }
}

/// Product page size and per-product variant admission limit bound one list request.
pub const MAX_STOREFRONT_LIST_PRICE_SKUS: usize =
    crate::MAX_PUBLISHED_PRODUCTS_PER_PAGE as usize * crate::dto::MAX_PRODUCT_VARIANTS;

/// Transactional and projection port for variant prices.
#[async_trait]
pub trait ProductPricingPort: Send + Sync {
    type Connection: Sync;
    type Transaction: Sync;
    type DatabaseError: Send;
    type CoreError: Send;

    /// Validates tenant-owned channel scopes and authors initial prices in the active
    /// product write transaction.
    /// The actor is preserved in each Pricing-owned PriceUpdated outbox envelope.
    async fn create_initial_prices_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        prices: Vec<InitialPrice>,
    ) -> Result<(), ProductPricingFailure<Self::DatabaseError, Self::CoreError>>;

    /// Replaces tenant-owned variant unscoped base prices in the active product write transaction.
    /// The actor is preserved in each Pricing-owned PriceUpdated outbox envelope.
    async fn replace_catalog_base_prices_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        prices: Vec<InitialPrice>,
    ) -> Result<(), ProductPricingFailure<Self::DatabaseError, Self::CoreError>>;

    /// Deletes all prices for the specified tenant-owned variants in the active product write transaction.
    async fn delete_prices_for_variants_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<(), ProductPricingFailure<Self::DatabaseError, Self::CoreError>>;

    /// Loads unscoped base prices for variants for admin or storefront catalog detail projections.
    /// Prove the tenant and parent of every SKU within the caller snapshot.
    /// Return only requested variant IDs, with distinct nonnil price IDs and at most one base
    /// row per SKU/currency. No base price for a requested SKU is a legitimate empty result.
    async fn load_catalog_base_prices_for_variants(
        &self,
        conn: PricingConnection<'_, Self::Connection, Self::Transaction>,
        tenant_id: Uuid,
        product_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<
        Vec<CatalogBasePriceSnapshot>,
        ProductPricingFailure<Self::DatabaseError, Self::CoreError>,
    >;

    /// Read all eligible channel-selected base currencies per exact SKU, in the
    /// caller's transaction. The owner proves tenant/parent and channel identity;
    /// exact channel rows shadow neutral rows only for the same SKU/currency.
    /// Price-list, region and quantity tiers are excluded. No price is a
    /// legitimate absence; an unavailable capability is not an empty result.
    async fn load_storefront_variant_base_prices_in_tx(
        &self,
        _txn: &Self::Transaction,
        _tenant_id: Uuid,
        _product_id: Uuid,
        _variant_ids: &[Uuid],
        _public_channel_slug: Option<&str>,
    ) -> Result<
        Vec<CatalogBasePriceSnapshot>,
        ProductPricingFailure<Self::DatabaseError, Self::CoreError>,
    > {
        Err(ProductPricingFailure::Unavailable)
    }

    /// Batched form of the exact SKU base-price read. Every SKU is paired
    /// with its expected Product; the owner must prove both in this transaction.
    /// Providers without a native batch can reuse their established single-Product read.
    async fn load_storefront_base_prices_batch_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_to_product: &HashMap<Uuid, Uuid>,
        public_channel_slug: Option<&str>,
    ) -> Result<
        Vec<CatalogBasePriceSnapshot>,
        ProductPricingFailure<Self::DatabaseError, Self::CoreError>,
    > {
        if tenant_id.is_nil()
            || variant_to_product.len() > MAX_STOREFRONT_BASE_PRICE_SKUS
            || variant_to_product
                .iter()
                .any(|(sku, product)| sku.is_nil() || product.is_nil())
        {
            return Err(ProductPricingFailure::Validation(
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
                return Err(ProductPricingFailure::Conflict(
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
    /// ordering for ties. Prove every requested tenant/SKU/parent in the same snapshot.
    /// Without a requested currency, a price is returned
    /// only if the eligible rows use one currency. Return only mapped Product identities
    /// and honor an explicit requested currency; an absent summary is legitimate.
    async fn load_storefront_list_prices(
        &self,
        conn: PricingConnection<'_, Self::Connection, Self::Transaction>,
        tenant_id: Uuid,
        variant_to_product: &HashMap<Uuid, Uuid>,
        variant_ids: &[Uuid],
        currency_code: Option<&str>,
        public_channel_slug: Option<&str>,
    ) -> Result<
        HashMap<Uuid, StorefrontProductListPrice>,
        ProductPricingFailure<Self::DatabaseError, Self::CoreError>,
    >;
}

#[cfg(test)]
mod tests {
    use super::*;

    // No Storage or owner runtime types are needed to implement the native contract.
    struct Handle(String);
    struct Unbound;
    type Failure = ProductPricingFailure<std::io::Error, std::io::Error>;

    #[async_trait]
    impl ProductPricingPort for Unbound {
        type Connection = Handle;
        type Transaction = Handle;
        type DatabaseError = std::io::Error;
        type CoreError = std::io::Error;

        async fn create_initial_prices_in_tx(
            &self,
            _: &Handle,
            _: Uuid,
            _: Uuid,
            _: Vec<InitialPrice>,
        ) -> Result<(), Failure> {
            Err(Failure::Unavailable)
        }
        async fn replace_catalog_base_prices_in_tx(
            &self,
            _: &Handle,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: Vec<InitialPrice>,
        ) -> Result<(), Failure> {
            Err(Failure::Unavailable)
        }
        async fn delete_prices_for_variants_in_tx(
            &self,
            _: &Handle,
            _: Uuid,
            _: &[Uuid],
        ) -> Result<(), Failure> {
            Err(Failure::Unavailable)
        }
        async fn load_catalog_base_prices_for_variants(
            &self,
            _: PricingConnection<'_, Handle, Handle>,
            _: Uuid,
            _: Uuid,
            _: &[Uuid],
        ) -> Result<Vec<CatalogBasePriceSnapshot>, Failure> {
            Err(Failure::Unavailable)
        }
        async fn load_storefront_list_prices(
            &self,
            _: PricingConnection<'_, Handle, Handle>,
            _: Uuid,
            _: &HashMap<Uuid, Uuid>,
            _: &[Uuid],
            _: Option<&str>,
            _: Option<&str>,
        ) -> Result<HashMap<Uuid, StorefrontProductListPrice>, Failure> {
            Err(Failure::Unavailable)
        }
    }

    #[tokio::test]
    async fn portable_lifecycle_accepts_noncopy_host_handles_and_missing_binding_fails_closed() {
        let tx = Handle("caller-owned".to_owned());
        let conn: PricingConnection<'_, Handle, Handle> = PricingConnection::Transaction(&tx);
        let copy = conn;
        assert!(matches!(conn, PricingConnection::Transaction(h) if h.0 == "caller-owned"));
        assert!(matches!(copy, PricingConnection::Transaction(h) if h.0 == "caller-owned"));
        let tenant = Uuid::new_v4();
        let variant = Uuid::new_v4();
        let product = Uuid::new_v4();
        let port = Unbound;
        assert!(matches!(
            port.load_storefront_base_prices_batch_in_tx(
                &tx,
                tenant,
                &HashMap::from([(variant, product)]),
                None
            )
            .await,
            Err(Failure::Unavailable)
        ));
        assert!(matches!(
            port.load_storefront_base_prices_batch_in_tx(
                &tx,
                tenant,
                &HashMap::from([(variant, Uuid::nil())]),
                None
            )
            .await,
            Err(Failure::Validation(_))
        ));
        assert!(
            port.load_storefront_base_prices_batch_in_tx(&tx, tenant, &HashMap::new(), None)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
