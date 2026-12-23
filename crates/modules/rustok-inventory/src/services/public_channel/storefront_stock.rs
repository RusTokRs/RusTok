use std::{collections::BTreeSet, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_inventory_ports::{
    MAX_STOREFRONT_STOCK_VARIANTS, STOREFRONT_STOCK_READ_CLAIM, StorefrontStockReadPort,
    StorefrontStockRequest, StorefrontStockSnapshot, StorefrontVariantStock,
};
use rustok_product_ports::{ProductVariantIdentitiesRequest, ProductVariantIdentityReadPort};
use sea_orm::{AccessMode, DatabaseConnection, DbBackend, IsolationLevel, TransactionTrait};
use uuid::Uuid;

use super::{load_stock_for_verified_skus, normalize_public_channel_slug};

struct InventoryStorefrontStockReader {
    db: DatabaseConnection,
    product: Arc<dyn ProductVariantIdentityReadPort>,
}

/// Product authority is explicitly selected by the host. This adapter does
/// not fall back to local Product tables if the selected read cannot prove scope.
pub fn in_process_storefront_stock_read_port(
    db: DatabaseConnection,
    product: Arc<dyn ProductVariantIdentityReadPort>,
) -> Arc<dyn StorefrontStockReadPort> {
    Arc::new(InventoryStorefrontStockReader { db, product })
}

fn incomplete_stock() -> PortError {
    PortError::unavailable(
        "inventory.storefront_stock_incomplete",
        "Inventory could not verify storefront stock",
    )
}

fn storage_error(_: sea_orm::DbErr) -> PortError {
    PortError::unavailable(
        "inventory.storefront_stock_unavailable",
        "Inventory storefront stock is temporarily unavailable",
    )
}

#[async_trait]
impl StorefrontStockReadPort for InventoryStorefrontStockReader {
    async fn read_storefront_stock(
        &self,
        mut context: PortContext,
        request: StorefrontStockRequest,
    ) -> Result<StorefrontStockSnapshot, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if context.actor.kind != PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == STOREFRONT_STOCK_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "inventory.storefront_stock_forbidden",
                "Inventory storefront stock access is denied",
            ));
        }
        let invalid = || {
            PortError::validation(
                "inventory.storefront_stock_invalid",
                "Invalid Inventory storefront stock scope",
            )
        };
        let tenant_id = context.tenant_id.parse::<Uuid>().map_err(|_| invalid())?;
        let ids = &request.variant_ids;
        let channel = normalize_public_channel_slug(context.channel.as_deref());
        if tenant_id.is_nil()
            || request.product_id.is_nil()
            || ids.is_empty()
            || ids.len() > MAX_STOREFRONT_STOCK_VARIANTS
            || ids.iter().any(Uuid::is_nil)
            || context.channel.as_ref().is_some_and(|slug| {
                channel.as_deref() != Some(slug.as_str())
                    || slug.len() > 128
                    || slug.chars().any(|c| c.is_control() || c.is_whitespace())
            })
        {
            return Err(invalid());
        }

        let expected = ids.iter().copied().collect::<BTreeSet<_>>();
        if expected.len() != ids.len() {
            return Err(invalid());
        }

        let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default().min(30_000));
        context.deadline_ms = Some(budget.as_millis() as u64);
        tokio::time::timeout(budget, async {
            let profiling = tracing::enabled!(
                target: "rustok_inventory::storefront_stock_profile", tracing::Level::DEBUG
            );
            let identity_started = profiling.then(std::time::Instant::now);
            let identities = self
                .product
                .read_variant_identities(
                    context,
                    ProductVariantIdentitiesRequest {
                        product_id: Some(request.product_id),
                        variant_ids: ids.clone(),
                    },
                )
                .await?;
            if let Some(identity_started) = identity_started {
                tracing::debug!(target: "rustok_inventory::storefront_stock_profile",
                    phase = "variant_identity",
                    elapsed_us = identity_started.elapsed().as_micros() as u64,
                    "Storefront detail phase");
            }
            let actual = identities
                .iter()
                .map(|row| row.variant_id)
                .collect::<BTreeSet<_>>();
            if actual != expected
                || identities.len() != ids.len()
                || identities
                    .iter()
                    .any(|row| row.product_id != request.product_id || row.tenant_id != tenant_id)
            {
                return Err(incomplete_stock());
            }

            // Hold one Inventory snapshot for item, level and location reads.
            // Product identity was proven by its selected owner, never by a table join.
            let stock_started = profiling.then(std::time::Instant::now);
            let txn = if self.db.get_database_backend() == DbBackend::Postgres {
                self.db
                    .begin_with_config(
                        Some(IsolationLevel::RepeatableRead),
                        Some(AccessMode::ReadOnly),
                    )
                    .await
            } else {
                self.db.begin().await
            }
            .map_err(storage_error)?;
            let quantities = load_stock_for_verified_skus(&txn, tenant_id, ids, channel.as_deref())
                .await
                .map_err(storage_error)?;
            if quantities.len() != ids.len() || !ids.iter().all(|id| quantities.contains_key(id)) {
                return Err(incomplete_stock());
            }
            let items = ids
                .iter()
                .map(|id| StorefrontVariantStock {
                    variant_id: *id,
                    available_quantity: quantities[id],
                })
                .collect();
            txn.commit().await.map_err(storage_error)?;
            if let Some(stock_started) = stock_started {
                tracing::debug!(target: "rustok_inventory::storefront_stock_profile",
                    phase = "inventory_transaction",
                    elapsed_us = stock_started.elapsed().as_micros() as u64,
                    "Storefront detail phase");
            }
            Ok(StorefrontStockSnapshot {
                product_id: request.product_id,
                items,
            })
        })
        .await
        .map_err(|_| {
            PortError::timeout(
                "inventory.storefront_stock_deadline",
                "Inventory storefront stock deadline elapsed",
            )
        })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortErrorKind};
    use rustok_product_ports::{ProductVariantIdentityListRequest, ProductVariantIdentitySnapshot};
    use sea_orm::{ConnectionTrait, Database, Statement};

    const TENANT: Uuid = Uuid::from_u128(1);
    const PRODUCT: Uuid = Uuid::from_u128(2);
    const STOCKED: Uuid = Uuid::from_u128(3);
    const EMPTY: Uuid = Uuid::from_u128(4);
    const MISSING_ITEM: Uuid = Uuid::from_u128(5);

    struct SelectedProduct(bool);

    #[async_trait]
    impl ProductVariantIdentityReadPort for SelectedProduct {
        async fn read_variant_identities(
            &self,
            scope: PortContext,
            request: ProductVariantIdentitiesRequest,
        ) -> Result<Vec<ProductVariantIdentitySnapshot>, PortError> {
            assert_eq!(scope.tenant_id, TENANT.to_string());
            assert_eq!(request.product_id, Some(PRODUCT));
            let tenant_id = if self.0 { TENANT } else { Uuid::from_u128(99) };
            Ok(request
                .variant_ids
                .into_iter()
                .map(|variant_id| ProductVariantIdentitySnapshot {
                    tenant_id,
                    product_id: PRODUCT,
                    variant_id,
                })
                .collect())
        }

        async fn list_product_variant_identities(
            &self,
            _: PortContext,
            _: ProductVariantIdentityListRequest,
        ) -> Result<Vec<ProductVariantIdentitySnapshot>, PortError> {
            panic!("storefront stock must prove only the requested SKU batch");
        }
    }

    fn scope(channel: &str) -> PortContext {
        PortContext::new(
            TENANT.to_string(),
            PortActor::service("inventory-stock-test"),
            "en",
            "inventory-storefront-stock",
        )
        .with_claim(STOREFRONT_STOCK_READ_CLAIM)
        .with_channel(channel)
        .with_deadline(Duration::from_secs(5))
    }

    fn request(variant_ids: Vec<Uuid>) -> StorefrontStockRequest {
        StorefrontStockRequest {
            product_id: PRODUCT,
            variant_ids,
        }
    }

    #[tokio::test]
    async fn storefront_stock_batch_checks_scope_before_inventory_queries() {
        // No Product or Inventory tables: all these outcomes occur before SQL.
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let port = in_process_storefront_stock_read_port(db, Arc::new(SelectedProduct(false)));
        assert_eq!(
            port.read_storefront_stock(scope("web"), request(vec![STOCKED, STOCKED]))
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Validation
        );
        assert_eq!(
            port.read_storefront_stock(scope("WEB"), request(vec![STOCKED]))
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Validation
        );
        assert_eq!(
            port.read_storefront_stock(
                scope("web"),
                request((10..=266).map(Uuid::from_u128).collect())
            )
            .await
            .unwrap_err()
            .kind,
            PortErrorKind::Validation
        );
        let mut no_claim = scope("web");
        no_claim.claims.clear();
        assert_eq!(
            port.read_storefront_stock(no_claim, request(vec![STOCKED]))
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Forbidden
        );
        assert_eq!(
            port.read_storefront_stock(scope("web"), request(vec![STOCKED]))
                .await
                .unwrap_err()
                .code,
            "inventory.storefront_stock_incomplete"
        );
    }

    #[tokio::test]
    async fn storefront_stock_batch_reads_exact_channel_stock_without_product_tables() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let statements = [
            "CREATE TABLE inventory_items (id TEXT PRIMARY KEY, variant_id TEXT NOT NULL, sku TEXT, requires_shipping BOOLEAN NOT NULL, metadata TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
            "CREATE TABLE inventory_levels (id TEXT PRIMARY KEY, inventory_item_id TEXT NOT NULL, location_id TEXT NOT NULL, stocked_quantity INTEGER NOT NULL, reserved_quantity INTEGER NOT NULL, incoming_quantity INTEGER NOT NULL, low_stock_threshold INTEGER, updated_at TEXT NOT NULL)",
            "CREATE TABLE stock_locations (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, deleted_at TEXT, metadata TEXT NOT NULL)",
        ];
        for sql in statements {
            db.execute_raw(Statement::from_string(DbBackend::Sqlite, sql))
                .await
                .unwrap();
        }
        let item = Uuid::from_u128(10);
        let empty_item = Uuid::from_u128(11);
        for (item, sku) in [(item, STOCKED), (empty_item, EMPTY)] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO inventory_items VALUES (?, ?, NULL, TRUE, '{}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [item.into(), sku.into()],
            )).await.unwrap();
        }
        for (i, channel, stocked) in [(20, "web", 7), (21, "store", 4)] {
            let location = Uuid::from_u128(i);
            let level = Uuid::from_u128(i + 10);
            let metadata =
                serde_json::json!({"channel_visibility": {"allowed_channel_slugs": [channel]}});
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO stock_locations VALUES (?, ?, NULL, ?)",
                [location.into(), TENANT.into(), metadata.into()],
            ))
            .await
            .unwrap();
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO inventory_levels VALUES (?, ?, ?, ?, 2, 0, NULL, '2026-01-01T00:00:00Z')",
                [level.into(), item.into(), location.into(), stocked.into()],
            )).await.unwrap();
        }

        let port = in_process_storefront_stock_read_port(db, Arc::new(SelectedProduct(true)));
        for (channel, quantity) in [("web", 5), ("store", 2), ("other", 0)] {
            let result = port
                .read_storefront_stock(scope(channel), request(vec![EMPTY, STOCKED]))
                .await
                .unwrap();
            assert_eq!(result.product_id, PRODUCT);
            assert_eq!(
                result.items,
                vec![
                    StorefrontVariantStock {
                        variant_id: EMPTY,
                        available_quantity: 0
                    },
                    StorefrontVariantStock {
                        variant_id: STOCKED,
                        available_quantity: quantity
                    },
                ]
            );
        }
        assert_eq!(
            port.read_storefront_stock(scope("web"), request(vec![STOCKED, MISSING_ITEM]))
                .await
                .unwrap_err()
                .code,
            "inventory.storefront_stock_incomplete"
        );
    }
}
