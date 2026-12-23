/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Native Product binding for the ORM-free Inventory lifecycle contract.

use std::collections::HashMap;

use async_trait::async_trait;
use sea_orm::{DatabaseConnection, DatabaseTransaction, DbErr};
use uuid::Uuid;

pub use rustok_product_ports::{
    MAX_CATALOG_DELETE_VARIANTS, ProductInitialInventory, ProductInventoryDeletionBlocker,
    ProductInventoryFailure, ProductInventoryPort, ProductInventoryQuantityBlocker,
};

pub type InventoryConnection<'a> =
    rustok_product_ports::InventoryConnection<'a, DatabaseConnection, DatabaseTransaction>;
pub type NativeProductInventoryPort = dyn ProductInventoryPort<
        Connection = DatabaseConnection,
        Transaction = DatabaseTransaction,
        DatabaseError = DbErr,
    >;
type InventoryFailure = ProductInventoryFailure<DbErr>;

pub trait AsInventoryConnection {
    fn as_inventory_connection(&self) -> InventoryConnection<'_>;
}

impl AsInventoryConnection for DatabaseConnection {
    fn as_inventory_connection(&self) -> InventoryConnection<'_> {
        InventoryConnection::Connection(self)
    }
}

impl AsInventoryConnection for DatabaseTransaction {
    fn as_inventory_connection(&self) -> InventoryConnection<'_> {
        InventoryConnection::Transaction(self)
    }
}

impl AsInventoryConnection for crate::services::write_transaction::ProductWriteTransaction {
    fn as_inventory_connection(&self) -> InventoryConnection<'_> {
        InventoryConnection::Transaction(self)
    }
}

/// Inventory behavior for a Product profile without an attached Inventory provider.
/// A missing provider cannot attest that a nonempty SKU deletion is safe.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopProductInventoryPort;

#[async_trait]
impl ProductInventoryPort for NoopProductInventoryPort {
    type Connection = DatabaseConnection;
    type Transaction = DatabaseTransaction;
    type DatabaseError = DbErr;

    async fn load_available_quantities(
        &self,
        _conn: InventoryConnection<'_>,
        _tenant_id: Uuid,
        _variant_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, i32>, InventoryFailure> {
        Ok(HashMap::new())
    }

    async fn load_available_inventory_by_variant_for_public_channel(
        &self,
        _conn: InventoryConnection<'_>,
        _tenant_id: Uuid,
        _public_channel_slug: Option<&str>,
        _variant_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, i32>, InventoryFailure> {
        Ok(HashMap::new())
    }

    async fn bootstrap_variants_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _actor_id: Uuid,
        items: Vec<ProductInitialInventory>,
    ) -> Result<(), InventoryFailure> {
        if items.iter().any(|item| item.available_quantity != 0) {
            return Err(InventoryFailure::InventoryQuantityBlocked(
                ProductInventoryQuantityBlocker::LocationUnavailable,
            ));
        }
        Ok(())
    }

    async fn update_initial_quantity_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _actor_id: Uuid,
        _variant_id: Uuid,
        quantity: i32,
        expected_quantity: i32,
    ) -> Result<(), InventoryFailure> {
        if quantity != 0 || expected_quantity != 0 {
            return Err(InventoryFailure::InventoryQuantityBlocked(
                ProductInventoryQuantityBlocker::LocationUnavailable,
            ));
        }
        Ok(())
    }

    async fn sync_variant_sku_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        _sku: Option<String>,
    ) -> Result<(), InventoryFailure> {
        if tenant_id.is_nil() || actor_id.is_nil() || variant_id.is_nil() {
            return Err(InventoryFailure::InventoryQuantityBlocked(
                ProductInventoryQuantityBlocker::InvalidRequest,
            ));
        }
        // No Inventory provider means this Product profile has no Inventory SKU row.
        Ok(())
    }

    async fn delete_records_for_variants_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _actor_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<(), InventoryFailure> {
        if variant_ids.is_empty() {
            return Ok(());
        }
        Err(InventoryFailure::InventoryDeletionBlocked(
            ProductInventoryDeletionBlocker::StateUnverified,
        ))
    }
}

#[cfg(test)]
mod tests {
    use sea_orm::{Database, TransactionTrait};

    use super::*;

    #[tokio::test]
    async fn missing_inventory_cannot_attest_sku_deletion() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let txn = db.begin().await.unwrap();
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let port = NoopProductInventoryPort;

        assert!(matches!(
            port.delete_records_for_variants_in_tx(&txn, tenant_id, actor_id, &[Uuid::new_v4()])
                .await,
            Err(InventoryFailure::InventoryDeletionBlocked(
                ProductInventoryDeletionBlocker::StateUnverified
            ))
        ));
        port.delete_records_for_variants_in_tx(&txn, tenant_id, actor_id, &[])
            .await
            .unwrap();
        txn.rollback().await.unwrap();
    }
}
