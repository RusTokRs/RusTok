/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Adapter implementing `rustok_product_ports::ProductInventoryPort` for the Product catalog.
//!
//! Provides transactional stock bootstrap, quantity updates, variant deletion cleanup,
//! and available stock projections without exposing private Inventory entities or table structures to Product.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use rustok_core::events::TransactionalEventBus;
use rustok_product_ports::{
    InventoryConnection, ProductInitialInventory, ProductInventoryDeletionBlocker,
    ProductInventoryFailure, ProductInventoryPort, ProductInventoryQuantityBlocker,
};
use sea_orm::{DatabaseConnection, DatabaseTransaction, DbErr, TransactionTrait};
use uuid::Uuid;

type InventoryFailure = ProductInventoryFailure<DbErr>;
type NativeInventoryConnection<'a> =
    InventoryConnection<'a, DatabaseConnection, DatabaseTransaction>;

use crate::services::bootstrap::{
    BootstrapService, CatalogDeletionBlocker, CatalogDeletionError, InitialInventory,
};
use crate::services::public_channel::load_stock_for_verified_skus;
use crate::{QuantityWriteBlocker, QuantityWriteError};

#[derive(Clone, Copy)]
enum StockProjectionScope<'a> {
    AllLocations,
    PublicChannel(Option<&'a str>),
}

/// Adapter providing ProductInventoryPort backed by the native Inventory database.
pub struct InventoryProductInventoryPortAdapter {
    _db: DatabaseConnection,
    events: TransactionalEventBus,
    product: crate::InventoryProductAvailabilityRuntime,
}

impl InventoryProductInventoryPortAdapter {
    pub fn new(db: DatabaseConnection, events: TransactionalEventBus) -> Self {
        Self::with_product_reference(
            db,
            events,
            crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
        )
    }

    pub fn with_product_reference(
        db: DatabaseConnection,
        events: TransactionalEventBus,
        product: crate::InventoryProductAvailabilityRuntime,
    ) -> Self {
        Self {
            _db: db,
            events,
            product,
        }
    }
    async fn read_quantities_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
        scope: StockProjectionScope<'_>,
    ) -> Result<HashMap<Uuid, i32>, DbErr> {
        self.product
            .require_owned_variants_in_tx(txn, tenant_id, variant_ids)
            .await?;
        match scope {
            StockProjectionScope::PublicChannel(slug) => {
                load_stock_for_verified_skus(txn, tenant_id, variant_ids, slug).await
            }
            StockProjectionScope::AllLocations => {
                BootstrapService::load_available_quantities_for_verified_skus(
                    txn,
                    tenant_id,
                    variant_ids,
                )
                .await
            }
        }
    }

    async fn read_quantities(
        &self,
        conn: NativeInventoryConnection<'_>,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
        scope: StockProjectionScope<'_>,
    ) -> Result<HashMap<Uuid, i32>, InventoryFailure> {
        if tenant_id.is_nil() || variant_ids.iter().any(Uuid::is_nil) {
            return Err(InventoryFailure::Database(DbErr::Custom(
                "Inventory variant identities are invalid".into(),
            )));
        }
        if variant_ids.is_empty() {
            return Ok(HashMap::new());
        }
        self.product.require_native_reference()?;
        match conn {
            InventoryConnection::Transaction(txn) => self
                .read_quantities_in_tx(txn, tenant_id, variant_ids, scope)
                .await
                .map_err(Into::into),
            InventoryConnection::Connection(db) => {
                // A pool read uses a short read-only scope. A borrowed caller
                // transaction above is never replaced or independently finished.
                let txn = db.begin().await?;
                let result = self
                    .read_quantities_in_tx(&txn, tenant_id, variant_ids, scope)
                    .await;
                let rollback = txn.rollback().await;
                let quantities = result?;
                rollback?;
                Ok(quantities)
            }
        }
    }
}

impl From<CatalogDeletionBlocker> for ProductInventoryDeletionBlocker {
    fn from(b: CatalogDeletionBlocker) -> Self {
        match b {
            CatalogDeletionBlocker::InvalidRequest => Self::InvalidRequest,
            CatalogDeletionBlocker::LimitExceeded => Self::LimitExceeded,
            CatalogDeletionBlocker::IdentityUnavailable => Self::IdentityUnavailable,
            CatalogDeletionBlocker::HistoryPresent => Self::HistoryPresent,
            CatalogDeletionBlocker::StockPresent => Self::StockPresent,
            CatalogDeletionBlocker::StateUnverified => Self::StateUnverified,
            CatalogDeletionBlocker::IsolationUnsupported => Self::IsolationUnsupported,
            CatalogDeletionBlocker::ConcurrentChange => Self::ConcurrentChange,
        }
    }
}

impl From<QuantityWriteBlocker> for ProductInventoryQuantityBlocker {
    fn from(b: QuantityWriteBlocker) -> Self {
        match b {
            QuantityWriteBlocker::InvalidRequest => Self::InvalidRequest,
            QuantityWriteBlocker::LimitExceeded => Self::LimitExceeded,
            QuantityWriteBlocker::IdentityUnavailable => Self::IdentityUnavailable,
            QuantityWriteBlocker::StateUnverified => Self::StateUnverified,
            QuantityWriteBlocker::LocationUnavailable => Self::LocationUnavailable,
            QuantityWriteBlocker::QuantityUnrepresentable => Self::QuantityUnrepresentable,
            QuantityWriteBlocker::InsufficientStock => Self::InsufficientStock,
            QuantityWriteBlocker::ConcurrentChange => Self::ConcurrentChange,
            QuantityWriteBlocker::IsolationUnsupported => Self::IsolationUnsupported,
            QuantityWriteBlocker::EventUnrepresentable => Self::EventUnrepresentable,
            QuantityWriteBlocker::PublicationUnverified => Self::PublicationUnverified,
        }
    }
}

fn map_catalog_deletion_error(err: CatalogDeletionError) -> InventoryFailure {
    match err {
        CatalogDeletionError::Rejected(b) => InventoryFailure::InventoryDeletionBlocked(b.into()),
        CatalogDeletionError::Database(err) => InventoryFailure::Database(err),
    }
}

fn map_quantity_write_error(err: QuantityWriteError) -> InventoryFailure {
    match err {
        QuantityWriteError::Rejected(b) => InventoryFailure::InventoryQuantityBlocked(b.into()),
        QuantityWriteError::VariantNotFound(id) => InventoryFailure::VariantNotFound(id),
        QuantityWriteError::Database(err) => InventoryFailure::Database(err),
        QuantityWriteError::Publication(rustok_core::error::Error::Database(err)) => {
            InventoryFailure::Database(err)
        }
        QuantityWriteError::Publication(_) => InventoryFailure::InventoryQuantityBlocked(
            ProductInventoryQuantityBlocker::PublicationUnverified,
        ),
    }
}

#[async_trait]
impl ProductInventoryPort for InventoryProductInventoryPortAdapter {
    type Connection = DatabaseConnection;
    type Transaction = DatabaseTransaction;
    type DatabaseError = DbErr;

    async fn load_available_quantities(
        &self,
        conn: NativeInventoryConnection<'_>,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, i32>, InventoryFailure> {
        self.read_quantities(
            conn,
            tenant_id,
            variant_ids,
            StockProjectionScope::AllLocations,
        )
        .await
    }

    async fn load_available_inventory_by_variant_for_public_channel(
        &self,
        conn: NativeInventoryConnection<'_>,
        tenant_id: Uuid,
        public_channel_slug: Option<&str>,
        variant_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, i32>, InventoryFailure> {
        self.read_quantities(
            conn,
            tenant_id,
            variant_ids,
            StockProjectionScope::PublicChannel(public_channel_slug),
        )
        .await
    }

    async fn bootstrap_variants_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        items: Vec<ProductInitialInventory>,
    ) -> Result<(), InventoryFailure> {
        if items.is_empty() {
            return Ok(());
        }
        // Admit every identity before creating a location or any inventory rows.
        if tenant_id.is_nil()
            || actor_id.is_nil()
            || items.len() > rustok_product_ports::MAX_PRODUCT_VARIANTS
            || items
                .iter()
                .any(|item| item.variant_id.is_nil() || item.available_quantity < 0)
        {
            return Err(InventoryFailure::InventoryQuantityBlocked(
                ProductInventoryQuantityBlocker::InvalidRequest,
            ));
        }
        let variant_ids: BTreeSet<_> = items.iter().map(|item| item.variant_id).collect();
        if variant_ids.len() != items.len() {
            return Err(InventoryFailure::InventoryQuantityBlocked(
                ProductInventoryQuantityBlocker::InvalidRequest,
            ));
        }
        // Lock all tenant-owned SKUs in stable order before obtaining any
        // location lock. The low-level bootstrap independently verifies ownership.
        for variant_id in variant_ids {
            self.product
                .find_variant_info_for_reservation(txn, tenant_id, variant_id)
                .await
                .map_err(InventoryFailure::Database)?
                .ok_or(InventoryFailure::VariantNotFound(variant_id))?;
        }
        let location = BootstrapService::ensure_default_location_in_tx(txn, tenant_id)
            .await
            .map_err(InventoryFailure::Database)?;

        for item in items {
            BootstrapService::create_initial_records_with_product_in_tx(
                txn,
                &self.events,
                &location,
                actor_id,
                InitialInventory {
                    variant_id: item.variant_id,
                    sku: item.sku,
                    available_quantity: item.available_quantity,
                },
                &self.product,
            )
            .await
            .map_err(InventoryFailure::Database)?;
        }
        Ok(())
    }

    async fn update_initial_quantity_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        quantity: i32,
        expected_quantity: i32,
    ) -> Result<(), InventoryFailure> {
        BootstrapService::update_initial_quantity_with_product_in_tx(
            txn,
            &self.events,
            tenant_id,
            actor_id,
            variant_id,
            quantity,
            expected_quantity,
            &self.product,
        )
        .await
        .map_err(map_quantity_write_error)
    }

    async fn sync_variant_sku_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        sku: Option<String>,
    ) -> Result<(), InventoryFailure> {
        BootstrapService::sync_variant_sku_with_product_in_tx(
            txn,
            tenant_id,
            actor_id,
            variant_id,
            sku,
            &self.product,
        )
        .await
        .map_err(map_quantity_write_error)
    }

    async fn delete_records_for_variants_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<(), InventoryFailure> {
        BootstrapService::delete_records_for_variants_with_product_in_tx(
            txn,
            &self.events,
            tenant_id,
            actor_id,
            variant_ids,
            &self.product,
        )
        .await
        .map_err(map_catalog_deletion_error)
    }
}

/// Creates an in-process adapter implementing `ProductInventoryPort`.
pub fn in_process_product_inventory_port(
    db: DatabaseConnection,
    events: TransactionalEventBus,
) -> Arc<
    dyn ProductInventoryPort<
            Connection = DatabaseConnection,
            Transaction = DatabaseTransaction,
            DatabaseError = DbErr,
        >,
> {
    Arc::new(InventoryProductInventoryPortAdapter::new(db, events))
}

/// Selected native lifecycle collaboration. No Product provider is constructed
/// implicitly when this constructor is used.
pub fn in_process_product_inventory_port_with_product_reference(
    db: DatabaseConnection,
    events: TransactionalEventBus,
    product: crate::InventoryProductAvailabilityRuntime,
) -> Arc<
    dyn ProductInventoryPort<
            Connection = DatabaseConnection,
            Transaction = DatabaseTransaction,
            DatabaseError = DbErr,
        >,
> {
    Arc::new(InventoryProductInventoryPortAdapter::with_product_reference(db, events, product))
}

#[cfg(test)]
mod lifecycle_contract_tests {
    use super::*;
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait};

    #[tokio::test]
    async fn selected_reverse_deletion_without_native_product_fails_before_any_inventory_query() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let port = in_process_product_inventory_port_with_product_reference(
            db.clone(),
            TransactionalEventBus::new(Arc::new(rustok_outbox_storage::OutboxTransport::new(
                db.clone(),
            ))),
            crate::InventoryProductAvailabilityRuntime::new(None),
        );
        let txn = db.begin().await.unwrap();
        let tenant = Uuid::new_v4();
        let variant = Uuid::new_v4();
        for conn in [
            InventoryConnection::Transaction(&txn),
            InventoryConnection::Connection(&db),
        ] {
            assert!(
                matches!(port.load_available_quantities(conn, tenant, &[variant]).await,
                Err(InventoryFailure::Database(DbErr::Custom(message))) if message == "Inventory Product transaction provider is unavailable")
            );
        }
        let error = port
            .delete_records_for_variants_in_tx(&txn, tenant, Uuid::new_v4(), &[variant])
            .await
            .unwrap_err();
        assert!(
            matches!(error, InventoryFailure::Database(DbErr::Custom(message))
            if message == "Inventory Product transaction provider is unavailable")
        );
        txn.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn portable_lifecycle_projection_reads_the_callers_transaction_and_refuses_foreign_scope()
    {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for sql in [
            "CREATE TABLE products (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL)",
            "CREATE TABLE product_variants (id TEXT PRIMARY KEY, product_id TEXT NOT NULL, tenant_id TEXT NOT NULL, sku TEXT, inventory_policy TEXT NOT NULL)",
            "CREATE TABLE inventory_items (id TEXT PRIMARY KEY, variant_id TEXT NOT NULL, sku TEXT, requires_shipping BOOLEAN NOT NULL, metadata TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
            "CREATE TABLE inventory_levels (id TEXT PRIMARY KEY, inventory_item_id TEXT NOT NULL, location_id TEXT NOT NULL, stocked_quantity INTEGER NOT NULL, reserved_quantity INTEGER NOT NULL, incoming_quantity INTEGER NOT NULL, low_stock_threshold INTEGER, updated_at TEXT NOT NULL)",
            "CREATE TABLE stock_locations (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, deleted_at TEXT, metadata TEXT NOT NULL)",
        ] {
            db.execute_unprepared(sql).await.unwrap();
        }
        let tenant = Uuid::new_v4();
        let product = Uuid::new_v4();
        let variant = Uuid::new_v4();
        let item = Uuid::new_v4();
        let location = Uuid::new_v4();
        let port = in_process_product_inventory_port(
            db.clone(),
            TransactionalEventBus::new(Arc::new(rustok_outbox_storage::OutboxTransport::new(
                db.clone(),
            ))),
        );
        let txn = db.begin().await.unwrap();
        for (sql, values) in [
            (
                "INSERT INTO products VALUES (?, ?)",
                vec![product.into(), tenant.into()],
            ),
            (
                "INSERT INTO product_variants VALUES (?, ?, ?, NULL, 'deny')",
                vec![variant.into(), product.into(), tenant.into()],
            ),
            (
                "INSERT INTO inventory_items VALUES (?, ?, NULL, TRUE, '{}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                vec![item.into(), variant.into()],
            ),
            (
                "INSERT INTO inventory_levels VALUES (?, ?, ?, 7, 2, 0, NULL, '2026-01-01T00:00:00Z')",
                vec![Uuid::new_v4().into(), item.into(), location.into()],
            ),
            (
                "INSERT INTO stock_locations VALUES (?, ?, NULL, '{}')",
                vec![location.into(), tenant.into()],
            ),
        ] {
            txn.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                sql,
                values,
            ))
            .await
            .unwrap();
        }
        let stock = port
            .load_available_quantities(InventoryConnection::Transaction(&txn), tenant, &[variant])
            .await
            .unwrap();
        assert_eq!(stock.get(&variant), Some(&5));
        assert!(matches!(
            port.load_available_quantities(
                InventoryConnection::Transaction(&txn),
                Uuid::new_v4(),
                &[variant]
            )
            .await,
            Err(InventoryFailure::Database(_))
        ));
        txn.rollback().await.unwrap();
        assert!(matches!(
            port.load_available_quantities(
                InventoryConnection::Connection(&db),
                tenant,
                &[variant]
            )
            .await,
            Err(InventoryFailure::Database(_))
        ));
    }

    #[test]
    fn every_inventory_blocker_survives_the_product_error_boundary() {
        use rustok_product::CommerceError;
        for blocker in CatalogDeletionBlocker::ALL {
            let expected: ProductInventoryDeletionBlocker = blocker.into();
            assert!(matches!(
                CommerceError::from(map_catalog_deletion_error(CatalogDeletionError::Rejected(blocker))),
                CommerceError::InventoryDeletionBlocked(actual) if actual == expected
            ));
        }
        for blocker in QuantityWriteBlocker::ALL {
            let expected: ProductInventoryQuantityBlocker = blocker.into();
            assert!(matches!(
                CommerceError::from(map_quantity_write_error(QuantityWriteError::Rejected(blocker))),
                CommerceError::InventoryQuantityBlocked(actual) if actual == expected
            ));
        }
        let missing = Uuid::new_v4();
        assert!(
            matches!(CommerceError::from(InventoryFailure::VariantNotFound(missing)),
            CommerceError::VariantNotFound(id) if id == missing)
        );
        assert!(
            matches!(CommerceError::from(InventoryFailure::Database(DbErr::Custom("private".into()))),
            CommerceError::Database(DbErr::Custom(ref message)) if message == "private")
        );
    }
}
