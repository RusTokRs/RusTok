//! Selected Product read capability for Inventory availability observations.
//! Native reservation acquisition and quantity writes select the separate transaction capability.
use rustok_api::{PortActor, PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_product_ports::{
    ProductVariantInventoryReference, ProductVariantInventoryReferenceReadPort,
    ProductVariantInventoryReferenceRequest, ProductVariantInventoryTransactionPort,
    VARIANT_INVENTORY_REFERENCE_READ_CLAIM, VariantLockLookup, VariantReference,
};
use sea_orm::{DatabaseTransaction, DbErr};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

pub type NativeProductVariantInventoryTransactionPort = dyn ProductVariantInventoryTransactionPort<Transaction = DatabaseTransaction, StorageError = DbErr>;

#[derive(Clone, Default)]
pub struct InventoryProductAvailabilityRuntime {
    product: Option<Arc<dyn ProductVariantInventoryReferenceReadPort>>,
    native_reference: Option<Arc<NativeProductVariantInventoryTransactionPort>>,
}

impl InventoryProductAvailabilityRuntime {
    pub fn new(product: Option<Arc<dyn ProductVariantInventoryReferenceReadPort>>) -> Self {
        Self {
            product,
            native_reference: None,
        }
    }

    /// Native composition is supplied by the caller/host. Inventory never
    /// selects or constructs a Product runtime.
    pub fn from_native_ports(
        ports: rustok_product_ports::ProductInventoryNativePorts<DatabaseTransaction, DbErr>,
    ) -> Self {
        Self::new(Some(ports.0)).with_native_reference(Some(ports.1))
    }

    pub fn from_native_transaction(
        port: Arc<NativeProductVariantInventoryTransactionPort>,
    ) -> Self {
        Self::new(None).with_native_reference(Some(port))
    }

    pub fn with_native_reference(
        mut self,
        port: Option<Arc<NativeProductVariantInventoryTransactionPort>>,
    ) -> Self {
        self.native_reference = port;
        self
    }

    /// True only when the composition root selected a same-transaction Product proof.
    /// This is an admission check, not proof that a particular SKU exists.
    pub fn has_native_reference(&self) -> bool {
        self.native_reference.is_some()
    }

    pub(crate) fn require_native_reference(
        &self,
    ) -> Result<&NativeProductVariantInventoryTransactionPort, DbErr> {
        self.native_reference.as_deref().ok_or_else(|| {
            DbErr::Custom("Inventory Product transaction provider is unavailable".into())
        })
    }

    pub(crate) async fn lock_variant_reference_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<VariantLockLookup, DbErr> {
        let reference = self
            .require_native_reference()?
            .lock_variant_reference_in_tx(txn, tenant_id, variant_id)
            .await?;
        if let VariantLockLookup::Found(ref variant) = reference {
            verify_native_reference(tenant_id, variant_id, variant)?;
        }
        Ok(reference)
    }

    pub(crate) async fn find_variant_info_for_reservation(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<crate::product_port::InventoryProductVariantInfo>, DbErr> {
        match self
            .lock_variant_reference_in_tx(txn, tenant_id, variant_id)
            .await?
        {
            VariantLockLookup::Found(variant) => Ok(Some(variant.into())),
            VariantLockLookup::NotFound | VariantLockLookup::ParentUnverified => Ok(None),
        }
    }

    pub(crate) async fn read_variant_reference_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<VariantReference>, DbErr> {
        let reference = self
            .require_native_reference()?
            .read_variant_reference_in_tx(txn, tenant_id, variant_id)
            .await?;
        if let Some(ref variant) = reference {
            verify_native_reference(tenant_id, variant_id, variant)?;
        }
        Ok(reference)
    }

    pub(crate) async fn read_variant_references_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<BTreeMap<Uuid, crate::product_port::InventoryProductVariantInfo>, PortError> {
        if variant_ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        crate::product_port::validate_variant_identity_batch(tenant_id, variant_ids)?;
        let requested: BTreeSet<_> = variant_ids.iter().copied().collect();
        let references = self
            .require_native_reference()
            .map_err(|_| crate::ports_impl::storage_unavailable())?
            .read_variant_references_in_tx(txn, tenant_id, variant_ids)
            .await
            .map_err(|error| match error {
                DbErr::Custom(_) => PortError::invariant_violation(
                    "inventory.variant_identity_invalid",
                    "stored Product variant identity is invalid",
                ),
                _ => crate::ports_impl::storage_unavailable(),
            })?;
        if references.len() > requested.len() {
            return Err(PortError::invariant_violation(
                "inventory.variant_identity_invalid",
                "stored Product variant identity is invalid",
            ));
        }
        let mut map = BTreeMap::new();
        for reference in references {
            if !requested.contains(&reference.variant_id)
                || verify_native_reference(tenant_id, reference.variant_id, &reference).is_err()
                || map.insert(reference.variant_id, reference.into()).is_some()
            {
                return Err(PortError::invariant_violation(
                    "inventory.variant_identity_invalid",
                    "stored Product variant identity is invalid",
                ));
            }
        }
        if map.len() != requested.len() {
            return Err(PortError::not_found(
                "inventory.variant_not_found",
                "inventory variant was not found",
            ));
        }
        Ok(map)
    }

    /// A Product stock projection may cover many variants. Prove the same
    /// sorted unique input in bounded owner batches, without extra locks or
    /// changing the caller's transaction. A missing ID is not empty stock.
    pub(crate) async fn require_owned_variants_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<(), DbErr> {
        if tenant_id.is_nil() || variant_ids.iter().any(Uuid::is_nil) {
            return Err(DbErr::Custom(
                "Inventory variant identities are invalid".into(),
            ));
        }
        if variant_ids.is_empty() {
            return Ok(());
        }
        let sorted = variant_ids
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let provider = self.require_native_reference()?;
        for batch in sorted.chunks(rustok_product_ports::MAX_VARIANT_IDENTITY_BATCH) {
            let actual = provider
                .list_owned_variant_ids_in_tx(txn, tenant_id, batch)
                .await?;
            if actual.as_slice() != batch {
                return Err(DbErr::Custom(
                    "Inventory variant identities are not all owned by the requested tenant".into(),
                ));
            }
        }
        Ok(())
    }

    /// Nonlocking parent proof, keeping the same caller-owned transaction.
    pub(crate) async fn verify_variant_parent_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<Uuid>, DbErr> {
        let result = self
            .require_native_reference()?
            .verify_variant_parent_in_tx(txn, tenant_id, variant_id)
            .await?;
        match result {
            None => Ok(None),
            Some(reference)
                if reference.tenant_id == tenant_id
                    && !tenant_id.is_nil()
                    && reference.variant_id == variant_id
                    && !variant_id.is_nil()
                    && !reference.product_id.is_nil() =>
            {
                Ok(Some(reference.product_id))
            }
            Some(_) => Err(DbErr::Custom(
                "Inventory Product parent reference scope is invalid".into(),
            )),
        }
    }

    pub(crate) async fn list_tenant_variant_ids_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        after: Option<Uuid>,
        limit: usize,
    ) -> Result<Vec<Uuid>, DbErr> {
        if tenant_id.is_nil()
            || after.is_some_and(|id| id.is_nil())
            || limit == 0
            || limit > rustok_product_ports::MAX_VARIANT_IDENTITY_BATCH
        {
            return Err(DbErr::Custom(
                "Inventory Product transaction page is invalid".into(),
            ));
        }
        let ids = self
            .require_native_reference()?
            .list_tenant_variant_ids_in_tx(txn, tenant_id, after, limit)
            .await?;
        if ids.len() > limit + 1
            || ids
                .iter()
                .any(|id| id.is_nil() || after.is_some_and(|cursor| *id <= cursor))
            || ids.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(DbErr::Custom(
                "Inventory Product transaction page is unverified".into(),
            ));
        }
        Ok(ids)
    }

    pub(crate) async fn lock_variants_for_deletion_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        sorted_variant_ids: &[Uuid],
    ) -> Result<bool, DbErr> {
        if tenant_id.is_nil()
            || sorted_variant_ids.is_empty()
            || sorted_variant_ids.len() > rustok_product_ports::MAX_CATALOG_DELETE_VARIANTS
            || sorted_variant_ids.iter().any(Uuid::is_nil)
            || sorted_variant_ids.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Ok(false);
        }
        self.require_native_reference()?
            .lock_variants_for_deletion_in_tx(txn, tenant_id, sorted_variant_ids)
            .await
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

fn verify_native_reference(
    tenant_id: Uuid,
    variant_id: Uuid,
    variant: &VariantReference,
) -> Result<(), DbErr> {
    if tenant_id.is_nil()
        || variant_id.is_nil()
        || variant.tenant_id != tenant_id
        || variant.variant_id != variant_id
        || variant.product_id.is_nil()
    {
        return Err(DbErr::Custom(
            "Inventory Product transaction reference scope is invalid".into(),
        ));
    }
    Ok(())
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
impl InventoryProductAvailabilityRuntime {
    pub(crate) fn embedded_native(db: sea_orm::DatabaseConnection) -> Self {
        Self::from_native_ports(rustok_product::in_process_product_inventory_reference_ports(&db))
    }

    pub(crate) fn embedded_transaction() -> Self {
        Self::from_native_transaction(
            rustok_product::in_process_product_variant_inventory_transaction_port(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use rustok_core::events::TransactionalEventBus;
    use rustok_inventory_ports::InventoryAvailabilityRequest;
    use sea_orm::{
        ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, TransactionTrait,
    };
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
    async fn selected_read_without_native_transaction_cannot_write_locally() {
        use rustok_inventory_ports::InventoryIdentityReservationRequest;
        let db = DatabaseConnection::default();
        let tenant = Uuid::new_v4();
        let variant = Uuid::new_v4();
        let selected = InventoryProductAvailabilityRuntime::new(Some(Arc::new(SelectedProduct {
            tenant,
            policy: "continue",
            calls: Arc::new(AtomicUsize::new(0)),
            foreign: false,
            stall: false,
        })));
        let service = crate::InventoryService::with_product_availability(
            db.clone(),
            events(&db),
            selected.clone(),
        );
        let error = service
            .set_inventory(tenant, Uuid::new_v4(), variant, 1)
            .await
            .unwrap_err();
        assert!(
            matches!(error, crate::QuantityWriteError::Database(DbErr::Custom(ref message))
            if message == "Inventory Product transaction provider is unavailable")
        );
        let runtime = crate::InventoryCheckoutRuntime::with_product_availability(
            db.clone(),
            events(&db),
            selected,
        );
        let error = runtime
            .reservation_port()
            .reserve_inventory_by_identity(
                scope(tenant).with_idempotency_key("selected-native-absent"),
                InventoryIdentityReservationRequest {
                    reservation_id: Uuid::new_v4(),
                    external_id: "selected-native-absent".into(),
                    variant_id: variant,
                    quantity: 1,
                    line_item_id: None,
                    metadata: serde_json::json!({}),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "inventory.database_unavailable");
    }

    struct TestNativeProduct {
        reference: VariantReference,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl ProductVariantInventoryTransactionPort for TestNativeProduct {
        type Transaction = DatabaseTransaction;
        type StorageError = DbErr;
        async fn read_variant_reference_in_tx(
            &self,
            _txn: &DatabaseTransaction,
            _tenant: Uuid,
            _variant: Uuid,
        ) -> Result<Option<VariantReference>, DbErr> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Some(self.reference.clone()))
        }
        async fn read_variant_references_in_tx(
            &self,
            _txn: &DatabaseTransaction,
            _tenant: Uuid,
            _variants: &[Uuid],
        ) -> Result<Vec<VariantReference>, DbErr> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![self.reference.clone()])
        }
        async fn verify_variant_parent_in_tx(
            &self,
            _txn: &DatabaseTransaction,
            _tenant: Uuid,
            _variant: Uuid,
        ) -> Result<Option<rustok_product_ports::ProductVariantParentReference>, DbErr> {
            Ok(Some(rustok_product_ports::ProductVariantParentReference {
                tenant_id: self.reference.tenant_id,
                variant_id: self.reference.variant_id,
                product_id: self.reference.product_id,
            }))
        }
        async fn list_tenant_variant_ids_in_tx(
            &self,
            _txn: &DatabaseTransaction,
            _tenant: Uuid,
            _after: Option<Uuid>,
            _limit: usize,
        ) -> Result<Vec<Uuid>, DbErr> {
            Ok(vec![self.reference.variant_id])
        }
        async fn list_owned_variant_ids_in_tx(
            &self,
            _txn: &DatabaseTransaction,
            _tenant: Uuid,
            _variants: &[Uuid],
        ) -> Result<Vec<Uuid>, DbErr> {
            Ok(vec![self.reference.variant_id])
        }
        async fn lock_variants_for_deletion_in_tx(
            &self,
            _txn: &DatabaseTransaction,
            _tenant: Uuid,
            _ids: &[Uuid],
        ) -> Result<bool, DbErr> {
            Ok(false)
        }
        async fn lock_variant_reference_in_tx(
            &self,
            _txn: &DatabaseTransaction,
            _tenant: Uuid,
            _variant: Uuid,
        ) -> Result<VariantLockLookup, DbErr> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(VariantLockLookup::Found(self.reference.clone()))
        }
    }

    #[tokio::test]
    async fn selected_native_reference_uses_supplied_provider_and_refuses_foreign_scope() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let variant = Uuid::new_v4();
        let reference = VariantReference {
            tenant_id: tenant,
            variant_id: variant,
            product_id: Uuid::new_v4(),
            sku: None,
            inventory_policy: "continue".into(),
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let selected = InventoryProductAvailabilityRuntime::new(None).with_native_reference(Some(
            Arc::new(TestNativeProduct {
                reference,
                calls: calls.clone(),
            }),
        ));
        let txn = db.begin().await.unwrap();
        let found = selected
            .find_variant_info_for_reservation(&txn, tenant, variant)
            .await
            .unwrap()
            .unwrap();
        assert!(found.allows_backorder());
        assert!(
            selected
                .read_variant_reference_in_tx(&txn, Uuid::new_v4(), variant)
                .await
                .is_err()
        );
        assert!(
            selected
                .find_variant_info_for_reservation(&txn, tenant, Uuid::new_v4())
                .await
                .is_err()
        );
        assert_eq!(
            selected
                .read_variant_references_in_tx(&txn, tenant, &[variant])
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            selected
                .read_variant_references_in_tx(&txn, tenant, &[Uuid::new_v4()])
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::InvariantViolation
        );
        assert_eq!(
            selected
                .read_variant_references_in_tx(&txn, tenant, &[variant, Uuid::new_v4()])
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::NotFound
        );
        assert_eq!(calls.load(Ordering::SeqCst), 6);
        assert!(
            selected
                .verify_variant_parent_in_tx(&txn, Uuid::new_v4(), variant)
                .await
                .is_err()
        );
        assert_eq!(
            selected
                .list_tenant_variant_ids_in_tx(&txn, tenant, None, 1)
                .await
                .unwrap(),
            vec![variant]
        );
        assert!(
            selected
                .list_tenant_variant_ids_in_tx(&txn, tenant, Some(variant), 1)
                .await
                .is_err()
        );
        assert!(
            !selected
                .lock_variants_for_deletion_in_tx(&txn, tenant, &[variant])
                .await
                .unwrap()
        );
        txn.rollback().await.unwrap();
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
        let runtime =
            rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events(&db));
        let external = rustok_product::ProductCatalogReadRuntime::external(runtime.read_port());
        assert!(external.variant_inventory_transaction_port().is_none());
        let replaced = runtime
            .clone()
            .with_variant_inventory_reference_read_port(port.clone());
        assert!(replaced.variant_inventory_transaction_port().is_none());
        let selected = InventoryProductAvailabilityRuntime::new(
            runtime.variant_inventory_reference_read_port(),
        )
        .with_native_reference(runtime.variant_inventory_transaction_port());
        let txn = db.begin().await.unwrap();
        txn.execute_unprepared("UPDATE product_variants SET inventory_policy = 'continue'")
            .await
            .unwrap();
        assert_eq!(
            selected
                .find_variant_info_for_reservation(&txn, tenant, variant)
                .await
                .unwrap()
                .unwrap()
                .inventory_policy,
            "continue"
        );
        assert!(
            selected
                .find_variant_info_for_reservation(&txn, tenant, corrupt_variant)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            selected
                .verify_variant_parent_in_tx(&txn, tenant, variant)
                .await
                .unwrap(),
            Some(parent)
        );
        assert_eq!(
            selected
                .verify_variant_parent_in_tx(&txn, tenant, corrupt_variant)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            selected
                .list_tenant_variant_ids_in_tx(&txn, tenant, None, 1)
                .await
                .unwrap(),
            vec![variant]
        );
        assert!(
            selected
                .list_tenant_variant_ids_in_tx(&txn, tenant, Some(variant), 1)
                .await
                .unwrap()
                .is_empty()
        );
        selected
            .require_owned_variants_in_tx(&txn, tenant, &[variant, variant])
            .await
            .unwrap();
        assert!(
            selected
                .require_owned_variants_in_tx(&txn, tenant, &[variant, corrupt_variant])
                .await
                .is_err()
        );
        assert!(
            selected
                .lock_variants_for_deletion_in_tx(&txn, tenant, &[variant])
                .await
                .unwrap()
        );
        assert!(
            !selected
                .lock_variants_for_deletion_in_tx(&txn, tenant, &[corrupt_variant])
                .await
                .unwrap()
        );
        assert!(
            !selected
                .lock_variants_for_deletion_in_tx(&txn, tenant, &[variant, variant])
                .await
                .unwrap()
        );
        txn.rollback().await.unwrap();
        let txn = db.begin().await.unwrap();
        assert_eq!(
            selected
                .read_variant_reference_in_tx(&txn, tenant, variant)
                .await
                .unwrap()
                .unwrap()
                .inventory_policy,
            "deny"
        );
        txn.rollback().await.unwrap();
    }
}
