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
//! Scope validation only. Product identity is supplied through the selected owner ports.

use rustok_api::PortError;
use rustok_product_ports::VariantReference;
use std::collections::BTreeSet;
use uuid::Uuid;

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

pub(crate) fn validate_variant_identity_batch(
    tenant_id: Uuid,
    variant_ids: &[Uuid],
) -> Result<(), PortError> {
    if tenant_id.is_nil() || variant_ids.iter().any(Uuid::is_nil) {
        return Err(PortError::validation(
            "inventory.variant_identity_invalid",
            "tenant and SKU identities must be non-nil UUIDs",
        ));
    }
    if variant_ids.len() > rustok_product_ports::MAX_VARIANT_IDENTITY_BATCH {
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

        let selected = crate::InventoryProductAvailabilityRuntime::embedded_native(db.clone());
        let context = rustok_api::PortContext::new(
            tenant_id.to_string(),
            rustok_api::PortActor::system(),
            "en",
            "foreign-parent",
        )
        .with_deadline(std::time::Duration::from_secs(2));
        let error = selected
            .read(&context, variant_id)
            .await
            .expect_err("foreign parent must not authorize the SKU");
        assert_eq!(error.code, "inventory.variant_not_found");
        let txn = db.begin().await.expect("begin reservation identity read");
        let batch_error = selected
            .read_variant_references_in_tx(&txn, tenant_id, &[variant_id])
            .await
            .expect_err("batch reads must not omit an unowned parent");
        assert_eq!(batch_error.code, "inventory.variant_not_found");
        assert!(
            selected
                .find_variant_info_for_reservation(&txn, tenant_id, variant_id)
                .await
                .expect("parent proof query")
                .is_none()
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
                &vec![variant_id; rustok_product_ports::MAX_VARIANT_IDENTITY_BATCH + 1],
            )
            .is_err()
        );
        assert!(validate_variant_identity_batch(Uuid::nil(), &[variant_id]).is_err());
    }
}
