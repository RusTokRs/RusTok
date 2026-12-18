use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DatabaseBackend::MySql {
            return add_checkpoint(manager).await;
        }
        let txn = manager.get_connection().begin().await?;
        add_checkpoint(&SchemaManager::new(&txn)).await?;
        match txn.get_database_backend() {
            DatabaseBackend::Postgres => {
                // VOLATILE is deliberate: the trigger must see the current cancellation's
                // earlier write in this very transaction, not a stale snapshot or Order metadata.
                txn.execute_unprepared(
                    r#"
                    CREATE FUNCTION checkout_inventory_cancellation_applied(
                        candidate_order UUID, candidate_tenant UUID, candidate_operation TEXT
                    ) RETURNS BOOLEAN LANGUAGE SQL VOLATILE AS $$
                        SELECT EXISTS (
                            SELECT 1 FROM checkout_operations
                            WHERE order_id = candidate_order AND tenant_id = candidate_tenant
                              AND id = candidate_operation::UUID
                              AND status = 'completed' AND stage = 'completed'
                              AND inventory_cancelled_at IS NOT NULL
                        );
                    $$;
                "#,
                )
                .await?;
                txn.execute_unprepared(&postgres_trigger(true)).await?;
            }
            DatabaseBackend::Sqlite => {
                txn.execute_unprepared(&sqlite_triggers(true)).await?;
            }
            _ => {}
        }
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DatabaseBackend::MySql {
            return drop_checkpoint(manager).await;
        }
        let txn = manager.get_connection().begin().await?;
        match txn.get_database_backend() {
            DatabaseBackend::Postgres => {
                txn.execute_unprepared(&postgres_trigger(false)).await?;
                txn.execute_unprepared(
                    "DROP FUNCTION checkout_inventory_cancellation_applied(UUID, UUID, TEXT)",
                )
                .await?;
            }
            DatabaseBackend::Sqlite => {
                txn.execute_unprepared(&sqlite_triggers(false)).await?;
            }
            _ => {}
        }
        drop_checkpoint(&SchemaManager::new(&txn)).await?;
        txn.commit().await
    }
}

async fn add_checkpoint(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .alter_table(
            Table::alter()
                .table(Alias::new("checkout_operations"))
                .add_column(
                    ColumnDef::new(Alias::new("inventory_cancelled_at"))
                        .timestamp_with_time_zone()
                        .null(),
                )
                .to_owned(),
        )
        .await
}

async fn drop_checkpoint(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .alter_table(
            Table::alter()
                .table(Alias::new("checkout_operations"))
                .drop_column(Alias::new("inventory_cancelled_at"))
                .to_owned(),
        )
        .await
}

fn postgres_trigger(fenced: bool) -> String {
    let fence = if fenced {
        r#"AND NOT (
            NEW.status = 'cancelled'
            AND checkout_inventory_cancellation_applied(
                NEW.id, NEW.tenant_id, NEW.metadata #>> '{checkout,operation_id}'
            )
        )"#
    } else {
        ""
    };
    format!(
        r#"
        DROP TRIGGER checkout_order_inventory_lifecycle_guard ON orders;
        CREATE TRIGGER checkout_order_inventory_lifecycle_guard
        BEFORE UPDATE OF status ON orders
        FOR EACH ROW
        WHEN (
            OLD.status IS DISTINCT FROM NEW.status
            AND NEW.metadata #>> '{{checkout,operation_id}}' IS NOT NULL
            {fence}
        )
        EXECUTE FUNCTION enforce_checkout_order_inventory_lifecycle();
        "#
    )
}

// SQLite uses separate stock and journal triggers. Preserve their previous bodies and add
// the same owner checkpoint predicate to both. Confirmation/shipping triggers are unchanged.
pub(super) fn sqlite_triggers(fenced: bool) -> String {
    let fence = if fenced {
        r#"
         AND NOT EXISTS (
             SELECT 1 FROM checkout_operations co
             WHERE co.order_id = NEW.id AND co.tenant_id = NEW.tenant_id
               AND (
                   lower(CAST(co.id AS TEXT)) = lower(json_extract(NEW.metadata, '$.checkout.operation_id'))
                   OR lower(hex(co.id)) = lower(replace(json_extract(NEW.metadata, '$.checkout.operation_id'), '-', ''))
               )
               AND co.status = 'completed' AND co.stage = 'completed'
               AND co.inventory_cancelled_at IS NOT NULL
         )"#
    } else {
        ""
    };
    sqlite_triggers_with_fence(fence)
}

pub(super) fn sqlite_triggers_with_fence(fence: &str) -> String {
    format!(
        r#"
        DROP TRIGGER order_inventory_release_on_cancel;
        DROP TRIGGER checkout_inventory_released_on_cancel;
        CREATE TRIGGER order_inventory_release_on_cancel
        BEFORE UPDATE OF status ON orders
        FOR EACH ROW
        WHEN OLD.status <> 'cancelled' AND NEW.status = 'cancelled'{fence}
        BEGIN
            SELECT CASE WHEN EXISTS (
                SELECT 1
                FROM inventory_levels il
                JOIN (
                    SELECT
                        ri.inventory_item_id,
                        ri.location_id,
                        SUM(ri.quantity) AS release_quantity
                    FROM reservation_items ri
                    JOIN order_line_items oli ON oli.id = ri.line_item_id
                    WHERE oli.order_id = NEW.id
                      AND ri.deleted_at IS NULL
                      AND ri.quantity > 0
                    GROUP BY ri.inventory_item_id, ri.location_id
                ) release
                  ON release.inventory_item_id = il.inventory_item_id
                 AND release.location_id = il.location_id
                WHERE il.reserved_quantity < release.release_quantity
            ) THEN RAISE(ABORT, 'inventory reservation ledger is inconsistent') END;

            UPDATE inventory_levels
            SET reserved_quantity = reserved_quantity - (
                    SELECT COALESCE(SUM(ri.quantity), 0)
                    FROM reservation_items ri
                    JOIN order_line_items oli ON oli.id = ri.line_item_id
                    WHERE oli.order_id = NEW.id
                      AND ri.inventory_item_id = inventory_levels.inventory_item_id
                      AND ri.location_id = inventory_levels.location_id
                      AND ri.deleted_at IS NULL
                ),
                updated_at = CURRENT_TIMESTAMP
            WHERE EXISTS (
                SELECT 1
                FROM reservation_items ri
                JOIN order_line_items oli ON oli.id = ri.line_item_id
                WHERE oli.order_id = NEW.id
                  AND ri.inventory_item_id = inventory_levels.inventory_item_id
                  AND ri.location_id = inventory_levels.location_id
                  AND ri.deleted_at IS NULL
            );

            UPDATE reservation_items
            SET quantity = 0,
                updated_at = CURRENT_TIMESTAMP,
                deleted_at = CURRENT_TIMESTAMP
            WHERE deleted_at IS NULL
              AND line_item_id IN (
                  SELECT oli.id
                  FROM order_line_items oli
                  WHERE oli.order_id = NEW.id
              );
        END;

        CREATE TRIGGER checkout_inventory_released_on_cancel
        AFTER UPDATE OF status ON orders
        FOR EACH ROW
        WHEN OLD.status <> 'cancelled'
         AND NEW.status = 'cancelled'
         AND json_extract(NEW.metadata, '$.checkout.operation_id') IS NOT NULL{fence}
        BEGIN
            UPDATE checkout_inventory_reservations
            SET status = 'released',
                released_at = CURRENT_TIMESTAMP,
                updated_at = CURRENT_TIMESTAMP,
                last_error_code = NULL,
                last_error_message = NULL
            WHERE tenant_id = NEW.tenant_id
              AND status = 'reserved'
              AND order_line_item_id IN (
                  SELECT oli.id
                  FROM order_line_items oli
                  WHERE oli.order_id = NEW.id
              );
        END;
        "#
    )
}
