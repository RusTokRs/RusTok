mod deletion;

pub use deletion::{CatalogDeletionBlocker, CatalogDeletionError, MAX_CATALOG_DELETE_VARIANTS};

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Set, Statement,
};
use std::collections::{BTreeSet, HashMap};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::PLATFORM_FALLBACK_LOCALE;
use rustok_commerce_foundation::entities;
use rustok_core::generate_id;

use crate::translation_changes::{
    StockLocationTranslationChangeLifecycle, record_stock_location_translation_change_in_tx,
};

use super::stock_location_translation::resource_revision as stock_location_translation_resource_revision;

/// Input for creating inventory state for a newly persisted Product variant.
/// The SKU is a snapshot and must match the current locked Product-owned SKU.
#[derive(Debug, Clone)]
pub struct InitialInventory {
    pub variant_id: Uuid,
    pub sku: Option<String>,
    pub available_quantity: i32,
}

/// Owner-owned, transaction-aware inventory bootstrap operations.
///
/// Product creation uses this native contract because the variant and its first
/// inventory records must commit or roll back together. It is intentionally not
/// a transport surface; no GraphQL or REST bootstrap contract exists yet.
pub struct BootstrapService;

impl BootstrapService {
    pub async fn ensure_default_location_in_tx<C>(
        conn: &C,
        tenant_id: Uuid,
    ) -> Result<entities::stock_location::Model, sea_orm::DbErr>
    where
        C: ConnectionTrait,
    {
        if tenant_id.is_nil() {
            return Err(sea_orm::DbErr::Custom(
                "tenant_id cannot be nil".to_string(),
            ));
        }
        if let Some(location) = Self::find_default_location_in_tx(conn, tenant_id).await? {
            return Ok(location);
        }
        if conn.get_database_backend() == sea_orm::DatabaseBackend::Postgres {
            let lock_key = format!("inventory:stock_location_bootstrap:{tenant_id}");
            conn.execute_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                [lock_key.into()],
            ))
            .await?;
            if let Some(location) = Self::find_default_location_in_tx(conn, tenant_id).await? {
                return Ok(location);
            }
        }

        let now = Utc::now();
        let location = entities::stock_location::ActiveModel {
            id: Set(generate_id()),
            tenant_id: Set(tenant_id),
            code: Set(Some("default".to_owned())),
            address_line1: Set(None),
            address_line2: Set(None),
            city: Set(None),
            province: Set(None),
            postal_code: Set(None),
            country_code: Set(None),
            phone: Set(None),
            metadata: Set(serde_json::json!({ "source": "inventory_bootstrap" })),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            deleted_at: Set(None),
        }
        .insert(conn)
        .await?;

        let translation = entities::stock_location_translation::ActiveModel {
            id: Set(generate_id()),
            stock_location_id: Set(location.id),
            locale: Set(PLATFORM_FALLBACK_LOCALE.to_owned()),
            name: Set("Default".to_owned()),
        }
        .insert(conn)
        .await?;

        let resource_revision = stock_location_translation_resource_revision(
            &location,
            std::slice::from_ref(&translation),
        );
        record_stock_location_translation_change_in_tx(
            conn,
            tenant_id,
            location.id,
            generate_id(),
            &resource_revision,
            StockLocationTranslationChangeLifecycle::Active,
        )
        .await
        .map_err(|error| match error {
            crate::StockLocationTranslationExactLocaleError::Database(error) => error,
            other => sea_orm::DbErr::Custom(format!(
                "Inventory bootstrap translation change journal write failed: {other}"
            )),
        })?;

        Ok(location)
    }

    pub async fn create_initial_records_in_tx(
        conn: &sea_orm::DatabaseTransaction,
        events: &rustok_core::events::TransactionalEventBus,
        location: &entities::stock_location::Model,
        actor_id: Uuid,
        input: InitialInventory,
        product: &crate::InventoryProductAvailabilityRuntime,
    ) -> Result<(), sea_orm::DbErr> {
        Self::create_initial_records_with_product_in_tx(
            conn, events, location, actor_id, input, product,
        )
        .await
    }

    #[instrument(skip(conn, events, location, input, product))]
    pub(crate) async fn create_initial_records_with_product_in_tx(
        conn: &sea_orm::DatabaseTransaction,
        events: &rustok_core::events::TransactionalEventBus,
        location: &entities::stock_location::Model,
        actor_id: Uuid,
        input: InitialInventory,
        product: &crate::InventoryProductAvailabilityRuntime,
    ) -> Result<(), sea_orm::DbErr> {
        if location.id.is_nil() {
            return Err(sea_orm::DbErr::Custom(
                "location.id cannot be nil".to_string(),
            ));
        }
        if actor_id.is_nil() {
            return Err(sea_orm::DbErr::Custom("actor_id cannot be nil".to_owned()));
        }
        if input.variant_id.is_nil() {
            return Err(sea_orm::DbErr::Custom(
                "variant_id cannot be nil".to_string(),
            ));
        }
        if input.available_quantity < 0 {
            return Err(sea_orm::DbErr::Custom(
                "available_quantity cannot be negative".to_string(),
            ));
        }
        if location.tenant_id.is_nil() {
            return Err(sea_orm::DbErr::Custom(
                "location.tenant_id cannot be nil".into(),
            ));
        }
        // INVARIANT: prove and lock the SKU (including its parent tenant) before
        // locking Inventory's location. The supplied model is not ownership proof.
        let variant = product
            .find_variant_info_for_reservation(conn, location.tenant_id, input.variant_id)
            .await?
            .ok_or_else(|| {
                sea_orm::DbErr::Custom(
                    "Initial inventory SKU ownership could not be verified".into(),
                )
            })?;
        let sku = crate::product_port::verify_variant_sku_snapshot(input.sku, variant.sku)
            .map_err(|()| {
                sea_orm::DbErr::Custom(
                    "Initial inventory SKU snapshot does not match the current Product variant"
                        .into(),
                )
            })?;
        let location_query = entities::stock_location::Entity::find_by_id(location.id)
            .filter(entities::stock_location::Column::TenantId.eq(location.tenant_id))
            .filter(entities::stock_location::Column::DeletedAt.is_null());
        let location_query = match conn.get_database_backend() {
            sea_orm::DatabaseBackend::Postgres | sea_orm::DatabaseBackend::MySql => {
                location_query.lock_exclusive()
            }
            sea_orm::DatabaseBackend::Sqlite => location_query,
            _ => {
                return Err(sea_orm::DbErr::Custom(
                    "Initial inventory isolation is unsupported".into(),
                ));
            }
        };
        let location = location_query.one(conn).await?.ok_or_else(|| {
            sea_orm::DbErr::Custom(
                "Initial inventory location is missing, foreign or archived".into(),
            )
        })?;
        let now = Utc::now();
        let inventory_item = entities::inventory_item::ActiveModel {
            id: Set(generate_id()),
            variant_id: Set(input.variant_id),
            sku: Set(sku),
            requires_shipping: Set(true),
            metadata: Set(serde_json::json!({ "source": "inventory_bootstrap" })),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(conn)
        .await?;

        entities::inventory_level::ActiveModel {
            id: Set(generate_id()),
            inventory_item_id: Set(inventory_item.id),
            location_id: Set(location.id),
            stocked_quantity: Set(input.available_quantity),
            reserved_quantity: Set(0),
            incoming_quantity: Set(0),
            low_stock_threshold: Set(None),
            updated_at: Set(now.into()),
        }
        .insert(conn)
        .await?;

        crate::source_history::record_created(
            conn,
            events,
            location.tenant_id,
            input.variant_id,
            Some(actor_id),
            product,
        )
        .await?;
        Ok(())
    }

    /// Synchronizes Inventory's SKU snapshot without changing stock levels or history.
    pub async fn sync_variant_sku_in_tx(
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        sku: Option<String>,
        product: &crate::InventoryProductAvailabilityRuntime,
    ) -> Result<(), super::QuantityWriteError> {
        Self::sync_variant_sku_with_product_in_tx(
            txn, tenant_id, actor_id, variant_id, sku, product,
        )
        .await
    }

    #[instrument(skip(txn, sku, product))]
    pub(crate) async fn sync_variant_sku_with_product_in_tx(
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        sku: Option<String>,
        product: &crate::InventoryProductAvailabilityRuntime,
    ) -> Result<(), super::QuantityWriteError> {
        super::quantity::sync_variant_sku(txn, tenant_id, actor_id, variant_id, sku, product).await
    }

    /// Read-only owner selector shared with quantity planning; creation is a separate operation.
    pub(super) async fn find_default_location_in_tx<C>(
        conn: &C,
        tenant_id: Uuid,
    ) -> Result<Option<entities::stock_location::Model>, sea_orm::DbErr>
    where
        C: ConnectionTrait,
    {
        if let Some(location) = entities::stock_location::Entity::find()
            .filter(entities::stock_location::Column::TenantId.eq(tenant_id))
            .filter(entities::stock_location::Column::Code.eq("default"))
            .filter(entities::stock_location::Column::DeletedAt.is_null())
            .order_by_asc(entities::stock_location::Column::CreatedAt)
            .order_by_asc(entities::stock_location::Column::Id)
            .one(conn)
            .await?
        {
            return Ok(Some(location));
        }
        entities::stock_location::Entity::find()
            .filter(entities::stock_location::Column::TenantId.eq(tenant_id))
            .filter(entities::stock_location::Column::DeletedAt.is_null())
            .order_by_asc(entities::stock_location::Column::CreatedAt)
            .order_by_asc(entities::stock_location::Column::Id)
            .one(conn)
            .await
    }

    /// Caller owns commit/rollback, including canonical stock notification and Product effects.
    pub async fn update_initial_quantity_in_tx(
        txn: &sea_orm::DatabaseTransaction,
        events: &rustok_core::events::TransactionalEventBus,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        quantity: i32,
        expected_quantity: i32,
        product: &crate::InventoryProductAvailabilityRuntime,
    ) -> Result<(), super::QuantityWriteError> {
        Self::update_initial_quantity_with_product_in_tx(
            txn,
            events,
            tenant_id,
            actor_id,
            variant_id,
            quantity,
            expected_quantity,
            product,
        )
        .await
    }

    #[instrument(skip(txn, events, product))]
    pub(crate) async fn update_initial_quantity_with_product_in_tx(
        txn: &sea_orm::DatabaseTransaction,
        events: &rustok_core::events::TransactionalEventBus,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        quantity: i32,
        expected_quantity: i32,
        product: &crate::InventoryProductAvailabilityRuntime,
    ) -> Result<(), super::QuantityWriteError> {
        if quantity < 0 {
            return Err(super::quantity::QuantityWriteBlocker::InvalidRequest.into());
        }
        super::quantity::write_quantity_with_expected(
            txn,
            events,
            tenant_id,
            actor_id,
            variant_id,
            super::quantity::Change::Set(quantity),
            Some(expected_quantity),
            None,
            product,
        )
        .await?;
        Ok(())
    }

    pub async fn load_available_quantities<
        C: super::public_channel::AsInventoryProjectionConnection,
    >(
        conn: &C,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
        product: &crate::InventoryProductAvailabilityRuntime,
    ) -> Result<HashMap<Uuid, i32>, sea_orm::DbErr> {
        if tenant_id.is_nil() {
            return Err(sea_orm::DbErr::Custom(
                "tenant_id must not be a nil UUID".into(),
            ));
        }
        if variant_ids.iter().any(Uuid::is_nil) {
            return Err(sea_orm::DbErr::Custom(
                "variant_ids must not contain a nil UUID".into(),
            ));
        }
        crate::product_inventory_port::read_product_scoped_quantities(
            product,
            conn.as_inventory_projection_connection(),
            tenant_id,
            variant_ids,
            crate::product_inventory_port::StockProjectionScope::AllLocations,
        )
        .await
    }

    /// Stock-only owner projection. The caller has proved the exact Product scope.
    pub(crate) async fn load_available_quantities_for_verified_skus<C: ConnectionTrait>(
        conn: &C,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, i32>, sea_orm::DbErr> {
        let item_to_variant =
            super::quantity::load_projection_item_bindings(conn, variant_ids).await?;
        let levels = super::quantity::load_projection_levels(conn, &item_to_variant).await?;

        // Admin totals retain archived locations for reconciliation, but a level
        // bound to a foreign or missing location is corrupt identity, never stock.
        let location_ids = levels
            .iter()
            .map(|level| level.location_id)
            .collect::<BTreeSet<_>>();
        super::public_channel::load_tenant_locations(conn, tenant_id, &location_ids).await?;

        super::quantity::available_by_variant(&item_to_variant, &levels)
    }

    /// Remove only proved empty bookkeeping; never purge stock or retained history.
    /// The caller must propagate errors and roll back the enclosing transaction.
    pub async fn delete_records_for_variants_in_tx(
        txn: &sea_orm::DatabaseTransaction,
        events: &rustok_core::events::TransactionalEventBus,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_ids: &[Uuid],
        product: &crate::InventoryProductAvailabilityRuntime,
    ) -> Result<(), CatalogDeletionError> {
        Self::delete_records_for_variants_with_product_in_tx(
            txn,
            events,
            tenant_id,
            actor_id,
            variant_ids,
            product,
        )
        .await
    }

    #[instrument(skip(txn, events, product))]
    pub(crate) async fn delete_records_for_variants_with_product_in_tx(
        txn: &sea_orm::DatabaseTransaction,
        events: &rustok_core::events::TransactionalEventBus,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_ids: &[Uuid],
        product: &crate::InventoryProductAvailabilityRuntime,
    ) -> Result<(), CatalogDeletionError> {
        deletion::delete_records(txn, events, tenant_id, actor_id, variant_ids, product).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, TransactionTrait};

    fn test_events(db: &sea_orm::DatabaseConnection) -> rustok_core::events::TransactionalEventBus {
        rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
            rustok_outbox_storage::OutboxTransport::new(db.clone()),
        ))
    }

    #[test]
    fn initial_inventory_sku_snapshot_must_match_canonical_product_sku() {
        use crate::product_port::verify_variant_sku_snapshot;

        assert_eq!(
            verify_variant_sku_snapshot(Some(" SKU-1 ".to_owned()), Some("SKU-1".to_owned()),),
            Ok(Some("SKU-1".to_owned()))
        );
        assert_eq!(
            verify_variant_sku_snapshot(Some("  ".to_owned()), None),
            Ok(None)
        );
        assert!(
            verify_variant_sku_snapshot(Some("SKU-1".to_owned()), Some("SKU-2".to_owned()),)
                .is_err()
        );
        assert!(verify_variant_sku_snapshot(Some("SKU-1".to_owned()), None).is_err());
    }

    #[test]
    fn initial_inventory_debug_derives_correctly() {
        let input = InitialInventory {
            variant_id: Uuid::new_v4(),
            sku: Some("SKU-123".to_string()),
            available_quantity: 10,
        };
        let formatted = format!("{input:?}");
        assert!(formatted.contains("SKU-123"));
        assert!(formatted.contains("10"));
    }

    #[tokio::test]
    async fn test_bootstrap_service_nil_location_guard() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let loc = entities::stock_location::Model {
            id: Uuid::nil(),
            tenant_id: Uuid::new_v4(),
            code: Some("default".to_string()),
            address_line1: None,
            address_line2: None,
            city: None,
            province: None,
            postal_code: None,
            country_code: None,
            phone: None,
            metadata: serde_json::json!({}),
            created_at: chrono::Utc::now().into(),
            updated_at: chrono::Utc::now().into(),
            deleted_at: None,
        };
        let input = InitialInventory {
            variant_id: Uuid::new_v4(),
            sku: None,
            available_quantity: 10,
        };
        let err = BootstrapService::create_initial_records_in_tx(
            &db.begin().await.unwrap(),
            &test_events(&db),
            &loc,
            Uuid::new_v4(),
            input,
            &crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
        )
        .await
        .expect_err("nil location.id must be rejected");
        assert!(err.to_string().contains("location.id cannot be nil"));
    }

    #[tokio::test]
    async fn test_bootstrap_service_nil_variant_and_negative_quantity_guards() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let loc = entities::stock_location::Model {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            code: Some("default".to_string()),
            address_line1: None,
            address_line2: None,
            city: None,
            province: None,
            postal_code: None,
            country_code: None,
            phone: None,
            metadata: serde_json::json!({}),
            created_at: chrono::Utc::now().into(),
            updated_at: chrono::Utc::now().into(),
            deleted_at: None,
        };
        let nil_variant_input = InitialInventory {
            variant_id: Uuid::nil(),
            sku: None,
            available_quantity: 10,
        };
        let err = BootstrapService::create_initial_records_in_tx(
            &db.begin().await.unwrap(),
            &test_events(&db),
            &loc,
            Uuid::new_v4(),
            nil_variant_input,
            &crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
        )
        .await
        .expect_err("nil variant_id must be rejected");
        assert!(err.to_string().contains("variant_id cannot be nil"));

        let negative_qty_input = InitialInventory {
            variant_id: Uuid::new_v4(),
            sku: None,
            available_quantity: -5,
        };
        let err = BootstrapService::create_initial_records_in_tx(
            &db.begin().await.unwrap(),
            &test_events(&db),
            &loc,
            Uuid::new_v4(),
            negative_qty_input,
            &crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
        )
        .await
        .expect_err("negative available_quantity must be rejected");
        assert!(
            err.to_string()
                .contains("available_quantity cannot be negative")
        );
    }

    #[tokio::test]
    async fn initial_inventory_requires_current_actor_before_any_bookkeeping_write() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let location = entities::stock_location::Model {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            code: Some("default".into()),
            address_line1: None,
            address_line2: None,
            city: None,
            province: None,
            postal_code: None,
            country_code: None,
            phone: None,
            metadata: serde_json::json!({}),
            created_at: chrono::Utc::now().into(),
            updated_at: chrono::Utc::now().into(),
            deleted_at: None,
        };
        let txn = db.begin().await.unwrap();
        let events = test_events(&db);
        let error = BootstrapService::create_initial_records_in_tx(
            &txn,
            &events,
            &location,
            Uuid::nil(),
            InitialInventory {
                variant_id: Uuid::new_v4(),
                sku: None,
                available_quantity: 0,
            },
            &crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("actor_id cannot be nil"));
        txn.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn test_bootstrap_service_update_initial_quantity_guards() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let txn = db.begin().await.unwrap();
        let events = test_events(&db);
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        for (variant, quantity) in [(Uuid::nil(), 5), (Uuid::new_v4(), -1)] {
            let error = BootstrapService::update_initial_quantity_in_tx(
                &txn,
                &events,
                tenant,
                actor,
                variant,
                quantity,
                0,
                &crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
            )
            .await
            .expect_err("invalid quantity input must fail before querying missing tables");
            assert!(matches!(
                error,
                super::super::quantity::QuantityWriteError::Rejected(
                    super::super::quantity::QuantityWriteBlocker::InvalidRequest
                )
            ));
        }
        txn.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn test_bootstrap_service_nil_slice_guards() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let err = BootstrapService::load_available_quantities(
            &db,
            Uuid::new_v4(),
            &[Uuid::nil()],
            &crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
        )
        .await
        .expect_err("nil variant_id in slice must be rejected");
        assert!(
            err.to_string()
                .contains("variant_ids must not contain a nil UUID")
        );

        let tenant_error = BootstrapService::load_available_quantities(
            &db,
            Uuid::nil(),
            &[],
            &crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
        )
        .await
        .expect_err("nil tenant must be rejected even for an empty projection");
        assert!(
            tenant_error
                .to_string()
                .contains("tenant_id must not be a nil UUID")
        );

        let txn = db.begin().await.unwrap();
        let events = test_events(&db);
        let err = BootstrapService::delete_records_for_variants_in_tx(
            &txn,
            &events,
            Uuid::new_v4(),
            Uuid::new_v4(),
            &[Uuid::new_v4(), Uuid::nil()],
            &crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
        )
        .await
        .expect_err("nil variant_id in delete slice must be rejected");
        assert!(matches!(
            err,
            CatalogDeletionError::Rejected(CatalogDeletionBlocker::InvalidRequest)
        ));
        txn.rollback().await.unwrap();
    }
}
