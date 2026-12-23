//! Selected Product read capability for Inventory availability observations.
//! Native reservation writes retain their separate co-located identity locks.
use rustok_api::{PortActor, PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_product_ports::{
    ProductVariantInventoryReference, ProductVariantInventoryReferenceReadPort,
    ProductVariantInventoryReferenceRequest, VARIANT_INVENTORY_REFERENCE_READ_CLAIM,
};
use sea_orm::DatabaseConnection;
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

#[derive(Clone, Default)]
pub struct InventoryProductAvailabilityRuntime {
    product: Option<Arc<dyn ProductVariantInventoryReferenceReadPort>>,
}

impl InventoryProductAvailabilityRuntime {
    pub fn new(product: Option<Arc<dyn ProductVariantInventoryReferenceReadPort>>) -> Self {
        Self { product }
    }

    /// Explicit embedded compatibility composition. Mounted hosts supply the
    /// selected Product runtime instead, including its absent capability.
    pub fn embedded_native(db: DatabaseConnection) -> Self {
        Self::new(Some(
            rustok_product::in_process_product_variant_inventory_reference_read_port(db),
        ))
    }

    pub async fn read(
        &self,
        context: &PortContext,
        variant_id: Uuid,
    ) -> Result<ProductVariantInventoryReference, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = context
            .tenant_id
            .trim()
            .parse::<Uuid>()
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::validation(
                    "inventory.variant_identity_invalid",
                    "Inventory tenant identity is invalid",
                )
            })?;
        if variant_id.is_nil() {
            return Err(PortError::validation(
                "inventory.variant_identity_invalid",
                "Inventory variant identity is invalid",
            ));
        }
        let provider = self.product.as_ref().ok_or_else(|| {
            PortError::unavailable(
                "inventory.product_reference_unavailable",
                "Inventory Product policy provider is unavailable",
            )
        })?;
        let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default().min(2000));
        let mut delegated = context.clone().with_deadline(budget);
        delegated.tenant_id = tenant_id.to_string();
        delegated.actor = PortActor::service("rustok-inventory.availability");
        delegated.claims = vec![VARIANT_INVENTORY_REFERENCE_READ_CLAIM.to_string()];
        delegated.roles.clear();
        let reference = tokio::time::timeout(
            budget,
            provider.read_variant_inventory_reference(
                delegated,
                ProductVariantInventoryReferenceRequest { variant_id },
            ),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "inventory.product_reference_timeout",
                "Inventory Product policy read timed out",
            )
        })?
        .map_err(map_product_reference_error)?;
        if reference.tenant_id != tenant_id
            || reference.variant_id != variant_id
            || reference.product_id.is_nil()
            || !["deny", "continue"].iter().any(|policy| {
                reference
                    .inventory_policy
                    .trim()
                    .eq_ignore_ascii_case(policy)
            })
        {
            return Err(PortError::invariant_violation(
                "inventory.product_reference_mismatch",
                "Inventory Product policy projection is invalid",
            ));
        }
        Ok(reference)
    }
}

fn map_product_reference_error(error: PortError) -> PortError {
    match error.kind {
        PortErrorKind::NotFound => PortError::not_found(
            "inventory.variant_not_found",
            "inventory variant was not found",
        ),
        PortErrorKind::Timeout => PortError::timeout(
            "inventory.product_reference_timeout",
            "Inventory Product policy read timed out",
        ),
        PortErrorKind::Unavailable => crate::ports_impl::storage_unavailable(),
        PortErrorKind::InvariantViolation => PortError::invariant_violation(
            "inventory.product_reference_mismatch",
            "Inventory Product policy projection is invalid",
        ),
        kind => PortError::new(
            kind,
            "inventory.product_reference_rejected",
            "Inventory Product policy read was refused",
            error.retryable,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use rustok_core::events::TransactionalEventBus;
    use rustok_inventory_ports::InventoryAvailabilityRequest;
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct SelectedProduct {
        tenant: Uuid,
        policy: &'static str,
        calls: Arc<AtomicUsize>,
        foreign: bool,
        stall: bool,
    }
    #[async_trait]
    impl ProductVariantInventoryReferenceReadPort for SelectedProduct {
        async fn read_variant_inventory_reference(
            &self,
            context: PortContext,
            request: ProductVariantInventoryReferenceRequest,
        ) -> Result<ProductVariantInventoryReference, PortError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(context.tenant_id, self.tenant.to_string());
            assert_eq!(
                context.actor,
                PortActor::service("rustok-inventory.availability")
            );
            assert_eq!(context.claims, [VARIANT_INVENTORY_REFERENCE_READ_CLAIM]);
            assert_eq!(context.correlation_id, "inventory-selected-test");
            assert_eq!(context.channel.as_deref(), Some("web"));
            if self.stall {
                return std::future::pending().await;
            }
            Ok(ProductVariantInventoryReference {
                tenant_id: if self.foreign {
                    Uuid::new_v4()
                } else {
                    self.tenant
                },
                product_id: Uuid::new_v4(),
                variant_id: request.variant_id,
                inventory_policy: self.policy.into(),
            })
        }
    }
    fn scope(tenant: Uuid) -> PortContext {
        PortContext::new(
            tenant.to_string(),
            PortActor::user("buyer"),
            "en",
            "inventory-selected-test",
        )
        .with_channel("web")
        .with_deadline(Duration::from_secs(2))
        .with_claim("unrelated-caller-claim")
    }
    fn events(db: &DatabaseConnection) -> TransactionalEventBus {
        TransactionalEventBus::new(Arc::new(rustok_outbox_storage::OutboxTransport::new(
            db.clone(),
        )))
    }
    #[tokio::test]
    async fn selected_inventory_policy_read_and_stock_use_no_product_tables() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let variant = Uuid::new_v4();
        let calls = Arc::new(AtomicUsize::new(0));
        for sql in [
            "CREATE TABLE inventory_items (id TEXT PRIMARY KEY, variant_id TEXT NOT NULL, sku TEXT, requires_shipping BOOLEAN NOT NULL, metadata TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
            "CREATE TABLE inventory_levels (id TEXT PRIMARY KEY, inventory_item_id TEXT NOT NULL, location_id TEXT NOT NULL, stocked_quantity INTEGER NOT NULL, reserved_quantity INTEGER NOT NULL, incoming_quantity INTEGER NOT NULL, low_stock_threshold INTEGER, updated_at TEXT NOT NULL)",
            "CREATE TABLE stock_locations (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, deleted_at TEXT, metadata TEXT NOT NULL)",
        ] {
            db.execute_raw(Statement::from_string(DbBackend::Sqlite, sql))
                .await
                .unwrap();
        }
        let item = Uuid::new_v4();
        let location = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite, "INSERT INTO inventory_items VALUES (?, ?, NULL, TRUE, '{}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')", [item.into(), variant.into()])).await.unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO stock_locations VALUES (?, ?, NULL, ?)",
            [
                location.into(),
                tenant.into(),
                serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["web"]}})
                    .into(),
            ],
        ))
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO inventory_levels VALUES (?, ?, ?, 7, 2, 0, NULL, '2026-01-01T00:00:00Z')",
            [Uuid::new_v4().into(), item.into(), location.into()],
        ))
        .await
        .unwrap();
        for (policy, requested, expected) in [
            ("deny", 5, true),
            ("deny", 6, false),
            ("continue", 500, true),
        ] {
            let selected =
                InventoryProductAvailabilityRuntime::new(Some(Arc::new(SelectedProduct {
                    tenant,
                    policy,
                    calls: calls.clone(),
                    foreign: false,
                    stall: false,
                })));
            let service = crate::InventoryCheckoutRuntime::with_product_availability(
                db.clone(),
                events(&db),
                selected,
            )
            .availability_port();
            let result = service
                .check_availability(
                    scope(tenant),
                    InventoryAvailabilityRequest {
                        variant_id: variant,
                        requested_quantity: requested,
                        channel_slug: Some("web".into()),
                    },
                )
                .await
                .unwrap();
            assert_eq!(result.available, expected);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn absent_foreign_and_stalled_product_policy_fail_closed_without_sql() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let variant = Uuid::new_v4();
        let calls = Arc::new(AtomicUsize::new(0));
        for (provider, expected) in [
            (None, "inventory.product_reference_unavailable"),
            (
                Some(Arc::new(SelectedProduct {
                    tenant,
                    policy: "continue",
                    calls: calls.clone(),
                    foreign: true,
                    stall: false,
                })
                    as Arc<dyn ProductVariantInventoryReferenceReadPort>),
                "inventory.product_reference_mismatch",
            ),
            (
                Some(Arc::new(SelectedProduct {
                    tenant,
                    policy: "continue",
                    calls: calls.clone(),
                    foreign: false,
                    stall: true,
                })
                    as Arc<dyn ProductVariantInventoryReferenceReadPort>),
                "inventory.product_reference_timeout",
            ),
        ] {
            let runtime = crate::InventoryCheckoutRuntime::with_product_availability(
                db.clone(),
                events(&db),
                InventoryProductAvailabilityRuntime::new(provider),
            );
            let error = runtime
                .availability_port()
                .check_availability(
                    scope(tenant).with_deadline(Duration::from_millis(50)),
                    InventoryAvailabilityRequest {
                        variant_id: variant,
                        requested_quantity: 1,
                        channel_slug: Some("web".into()),
                    },
                )
                .await
                .unwrap_err();
            assert_eq!(error.code, expected);
        }
    }

    #[tokio::test]
    async fn owner_reference_checks_service_admission_and_parent_tenant() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for sql in [
            "CREATE TABLE products (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL)",
            "CREATE TABLE product_variants (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL, product_id TEXT NOT NULL, sku TEXT, inventory_policy TEXT NOT NULL)",
        ] {
            db.execute_raw(Statement::from_string(DbBackend::Sqlite, sql))
                .await
                .unwrap();
        }
        let tenant = Uuid::new_v4();
        let other = Uuid::new_v4();
        let parent = Uuid::new_v4();
        let foreign_parent = Uuid::new_v4();
        let variant = Uuid::new_v4();
        let corrupt_variant = Uuid::new_v4();
        for (id, owner) in [(parent, tenant), (foreign_parent, other)] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO products VALUES (?, ?)",
                [id.into(), owner.into()],
            ))
            .await
            .unwrap();
        }
        for (id, parent_id) in [(variant, parent), (corrupt_variant, foreign_parent)] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO product_variants VALUES (?, ?, ?, NULL, 'continue')",
                [id.into(), tenant.into(), parent_id.into()],
            ))
            .await
            .unwrap();
        }
        let port =
            rustok_product::in_process_product_variant_inventory_reference_read_port(db.clone());
        let scope = |tenant: Uuid| {
            PortContext::new(
                tenant.to_string(),
                PortActor::service("inventory-test"),
                "en",
                "inventory-reference",
            )
            .with_deadline(Duration::from_secs(2))
        };
        let request = ProductVariantInventoryReferenceRequest {
            variant_id: variant,
        };
        assert_eq!(
            port.read_variant_inventory_reference(scope(tenant), request.clone())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Forbidden
        );
        let admitted = scope(tenant).with_claim(VARIANT_INVENTORY_REFERENCE_READ_CLAIM);
        let result = port
            .read_variant_inventory_reference(admitted.clone(), request.clone())
            .await
            .unwrap();
        assert_eq!(result.tenant_id, tenant);
        assert_eq!(result.product_id, parent);
        assert_eq!(result.variant_id, variant);
        assert_eq!(result.inventory_policy, "continue");
        for (context, request) in [
            (
                scope(other).with_claim(VARIANT_INVENTORY_REFERENCE_READ_CLAIM),
                request,
            ),
            (
                admitted.clone(),
                ProductVariantInventoryReferenceRequest {
                    variant_id: corrupt_variant,
                },
            ),
        ] {
            assert_eq!(
                port.read_variant_inventory_reference(context, request)
                    .await
                    .unwrap_err()
                    .kind,
                PortErrorKind::NotFound
            );
        }
        db.execute_unprepared("UPDATE product_variants SET inventory_policy = 'deny'")
            .await
            .unwrap();
        let refreshed = port
            .read_variant_inventory_reference(
                admitted,
                ProductVariantInventoryReferenceRequest {
                    variant_id: variant,
                },
            )
            .await
            .unwrap();
        assert_eq!(refreshed.inventory_policy, "deny");
    }
}
