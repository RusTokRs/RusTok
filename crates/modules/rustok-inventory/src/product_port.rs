/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Variant identity boundary for Inventory consumption.
//!
//! The current adapter reads the co-located Product schema. Transactional write paths
//! keep their own locking identity checks within the shared database transaction.

use std::collections::{BTreeSet, HashMap};

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbErr,
};
use uuid::Uuid;

use rustok_product::services::catalog_references::{
    VariantLockLookup, VariantReference, find_variant_reference_in_conn,
    find_variant_references_in_conn, list_tenant_variant_ids_in_conn,
    lock_variant_reference_with_parent_proof_in_tx,
};

/// Validated product variant metadata required by Inventory business operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryProductVariantInfo {
    pub variant_id: Uuid,
    pub product_id: Uuid,
    pub tenant_id: Uuid,
    pub sku: Option<String>,
    pub inventory_policy: String,
}

impl InventoryProductVariantInfo {
    pub fn id(&self) -> Uuid {
        self.variant_id
    }

    pub fn allows_backorder(&self) -> bool {
        crate::inventory_policy_allows_backorder(&self.inventory_policy)
    }
}

impl From<VariantReference> for InventoryProductVariantInfo {
    fn from(reference: VariantReference) -> Self {
        Self {
            variant_id: reference.variant_id,
            product_id: reference.product_id,
            tenant_id: reference.tenant_id,
            sku: reference.sku,
            inventory_policy: reference.inventory_policy,
        }
    }
}

/// Normalize and verify a caller SKU snapshot against the current Product-owned SKU.
pub(crate) fn verify_variant_sku_snapshot(
    supplied: Option<String>,
    canonical: Option<String>,
) -> Result<Option<String>, ()> {
    let normalize = |sku: Option<String>| {
        sku.map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let supplied = normalize(supplied);
    let canonical = normalize(canonical);
    if supplied == canonical {
        Ok(canonical)
    } else {
        Err(())
    }
}

/// Hexagonal port decoupling Inventory from Product persistence.
///
/// Implementations may execute in-process via `rustok_product`,
/// over network transports via `rustok_product_ports::grpc` (gRPC),
/// or fall back to local database queries when running in single-database mode.
#[async_trait]
pub trait InventoryProductPort: Send + Sync {
    /// Validates tenant ownership of a variant and returns its identity and inventory policy.
    async fn get_variant_info(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<InventoryProductVariantInfo, PortError>;

    /// Validates a batch of variants for a tenant and returns their parent product IDs and policies.
    async fn get_variants_info(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<Vec<InventoryProductVariantInfo>, PortError>;

    /// Paginates through variant IDs for a given tenant.
    async fn list_tenant_variant_ids(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        after_variant_id: Option<Uuid>,
        limit: usize,
    ) -> Result<Vec<Uuid>, PortError>;
}

/// Fallback adapter using local SeaORM database connection when no separate Product service is configured.
#[derive(Clone)]
pub struct DatabaseFallbackProductAdapter {
    db: DatabaseConnection,
}

impl DatabaseFallbackProductAdapter {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl InventoryProductPort for DatabaseFallbackProductAdapter {
    async fn get_variant_info(
        &self,
        _context: &PortContext,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<InventoryProductVariantInfo, PortError> {
        get_variant_info_from_conn(&self.db, tenant_id, variant_id).await
    }

    async fn get_variants_info(
        &self,
        _context: &PortContext,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<Vec<InventoryProductVariantInfo>, PortError> {
        get_variants_info_from_conn(&self.db, tenant_id, variant_ids).await
    }

    async fn list_tenant_variant_ids(
        &self,
        _context: &PortContext,
        tenant_id: Uuid,
        after_variant_id: Option<Uuid>,
        limit: usize,
    ) -> Result<Vec<Uuid>, PortError> {
        list_tenant_variant_ids_from_conn(&self.db, tenant_id, after_variant_id, limit).await
    }
}

/// Helper function to load variant metadata from an active database connection or transaction.
pub async fn get_variant_info_from_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> Result<InventoryProductVariantInfo, PortError> {
    if tenant_id.is_nil() || variant_id.is_nil() {
        return Err(PortError::validation(
            "inventory.variant_identity_invalid",
            "tenant and SKU identities must be non-nil UUIDs",
        ));
    }
    find_variant_info_from_conn(conn, tenant_id, variant_id)
        .await
        .map_err(|_| crate::ports_impl::storage_unavailable())?
        .ok_or_else(|| {
            PortError::not_found(
                "inventory.variant_not_found",
                "inventory variant was not found",
            )
        })
}

pub(crate) async fn find_variant_info_from_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> Result<Option<InventoryProductVariantInfo>, DbErr> {
    find_variant_reference_in_conn(conn, tenant_id, variant_id)
        .await
        .map(|row| row.map(Into::into))
}

/// New allocations must serialize their policy/identity read with Product edits and
/// deletion before acquiring an Inventory item lock. Release/adoption paths
/// retain nonlocking Product reads, avoiding inversion of their item lock order.
pub(crate) async fn find_variant_info_for_reservation(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> Result<Option<InventoryProductVariantInfo>, DbErr> {
    match lock_variant_reference_with_parent_proof_in_tx(txn, tenant_id, variant_id).await? {
        VariantLockLookup::Found(variant) => Ok(Some(variant.into())),
        VariantLockLookup::NotFound | VariantLockLookup::ParentUnverified => Ok(None),
    }
}

/// Helper function to load batch variant metadata from an active database connection or transaction.
pub async fn get_variants_info_from_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    variant_ids: &[Uuid],
) -> Result<Vec<InventoryProductVariantInfo>, PortError> {
    let rows = find_variants_info_from_conn(conn, tenant_id, variant_ids).await?;
    if rows.len() != variant_ids.len() {
        return Err(PortError::not_found(
            "inventory.variant_not_found",
            "one or more inventory variants were not found in the current tenant",
        ));
    }
    let mut by_id = rows
        .into_iter()
        .map(|variant| (variant.variant_id, variant))
        .collect::<HashMap<_, _>>();
    if by_id.len() != variant_ids.len() {
        return Err(PortError::invariant_violation(
            "inventory.variant_identity_duplicate",
            "stored Product variant identities are not unique",
        ));
    }
    variant_ids
        .iter()
        .map(|variant_id| {
            by_id.remove(variant_id).ok_or_else(|| {
                PortError::not_found(
                    "inventory.variant_not_found",
                    "one or more inventory variants were not found in the current tenant",
                )
            })
        })
        .collect()
}

pub(crate) async fn find_variants_info_from_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    variant_ids: &[Uuid],
) -> Result<Vec<InventoryProductVariantInfo>, PortError> {
    if variant_ids.is_empty() {
        return Ok(Vec::new());
    }
    validate_variant_identity_batch(tenant_id, variant_ids)?;
    let rows = find_variant_references_in_conn(conn, tenant_id, variant_ids)
        .await
        .map_err(|error| match error {
            DbErr::Custom(_) => PortError::invariant_violation(
                "inventory.variant_identity_invalid",
                "stored Product variant identity is invalid",
            ),
            _ => crate::ports_impl::storage_unavailable(),
        })?;

    Ok(rows.into_iter().map(Into::into).collect())
}

fn validate_variant_identity_batch(tenant_id: Uuid, variant_ids: &[Uuid]) -> Result<(), PortError> {
    if tenant_id.is_nil() || variant_ids.iter().any(Uuid::is_nil) {
        return Err(PortError::validation(
            "inventory.variant_identity_invalid",
            "tenant and SKU identities must be non-nil UUIDs",
        ));
    }
    if variant_ids.len() > rustok_product::MAX_VARIANT_IDENTITY_BATCH {
        return Err(PortError::validation(
            "inventory.variant_identity_batch_invalid",
            "request no more than 256 SKU identities",
        ));
    }
    if variant_ids.iter().copied().collect::<BTreeSet<_>>().len() != variant_ids.len() {
        return Err(PortError::validation(
            "inventory.variant_identity_duplicate",
            "request each SKU identity only once",
        ));
    }
    Ok(())
}

/// Helper function to paginate through tenant variant IDs from an active database connection.
/// Returns one extra ID beyond `limit` so the caller can detect another page.
pub async fn list_tenant_variant_ids_from_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    after_variant_id: Option<Uuid>,
    limit: usize,
) -> Result<Vec<Uuid>, PortError> {
    if tenant_id.is_nil()
        || after_variant_id.is_some_and(|id| id.is_nil())
        || limit == 0
        || limit > rustok_product::MAX_VARIANT_IDENTITY_BATCH
    {
        return Err(PortError::validation(
            "inventory.variant_identity_page_invalid",
            "request a non-nil tenant, optional non-nil cursor, and a page size from 1 to 256",
        ));
    }
    let ids = list_tenant_variant_ids_in_conn(conn, tenant_id, after_variant_id, limit)
        .await
        .map_err(|_| crate::ports_impl::storage_unavailable())?;

    if ids.iter().any(Uuid::is_nil) {
        return Err(PortError::invariant_violation(
            "inventory.variant_identity_invalid",
            "stored Product variant identity is invalid",
        ));
    }
    Ok(ids)
}

#[cfg(test)]
mod reservation_variant_tests {
    use super::*;

    #[tokio::test]
    async fn tenant_variant_reads_reject_cross_tenant_parent_bindings() {
        use sea_orm::{ConnectionTrait, Database, DatabaseBackend, Statement, TransactionTrait};

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect Product identity fixture");
        for sql in [
            "CREATE TABLE products (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL)",
            "CREATE TABLE product_variants (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL, product_id TEXT NOT NULL, sku TEXT, inventory_policy TEXT NOT NULL)",
        ] {
            db.execute_raw(Statement::from_string(DatabaseBackend::Sqlite, sql))
                .await
                .expect("create Product identity table");
        }
        let tenant_id = Uuid::new_v4();
        let foreign_tenant_id = Uuid::new_v4();
        let foreign_product_id = Uuid::new_v4();
        let variant_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO products (id, tenant_id) VALUES (?, ?)",
            [foreign_product_id.into(), foreign_tenant_id.into()],
        ))
        .await
        .expect("insert foreign Product");
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO product_variants (id, tenant_id, product_id, sku, inventory_policy) VALUES (?, ?, ?, ?, ?)",
            [variant_id.into(), tenant_id.into(), foreign_product_id.into(), "SKU-X".into(), "deny".into()],
        ))
        .await
        .expect("insert mismatched ProductVariant");

        let error = get_variant_info_from_conn(&db, tenant_id, variant_id)
            .await
            .expect_err("foreign parent must not authorize the SKU");
        assert_eq!(error.code, "inventory.variant_not_found");
        let batch_error = get_variants_info_from_conn(&db, tenant_id, &[variant_id])
            .await
            .expect_err("batch reads must not omit an unowned parent");
        assert_eq!(batch_error.code, "inventory.variant_not_found");

        let txn = db.begin().await.expect("begin reservation identity read");
        assert!(
            find_variant_info_for_reservation(&txn, tenant_id, variant_id)
                .await
                .expect("parent proof query")
                .is_none(),
            "reservation must reject a Variant whose parent belongs to another tenant",
        );
        txn.rollback().await.expect("rollback identity fixture");
    }

    #[test]
    fn variant_identity_batch_rejects_duplicate_and_unbounded_requests() {
        let tenant_id = Uuid::new_v4();
        let variant_id = Uuid::new_v4();
        assert!(validate_variant_identity_batch(tenant_id, &[variant_id, variant_id]).is_err());
        assert!(
            validate_variant_identity_batch(
                tenant_id,
                &vec![variant_id; rustok_product::MAX_VARIANT_IDENTITY_BATCH + 1],
            )
            .is_err()
        );
        assert!(validate_variant_identity_batch(Uuid::nil(), &[variant_id]).is_err());
    }
}
