//! PostgreSQL row-lock regression at the embedded Inventory write boundary.
use std::time::Duration;

use rustok_api::PortError;
use rustok_inventory::{
    entities::{inventory_item, inventory_level, reservation_item, stock_location},
    return_restock::{in_process_return_restock_port, ledger},
    shipment_stock::InventoryShipmentRuntime,
};
use rustok_inventory_ports::{
    InventoryShipmentPreparationPort, ReturnRestockLine, ReturnRestockOutcome, ShipmentStockAction,
    ShipmentStockBatch, ShipmentStockLine,
};
use sea_orm::{
    ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
    DatabaseTransaction, DbBackend, EntityTrait, PaginatorTrait, QueryFilter, Schema, Statement,
    TransactionTrait, Value,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

use super::super::{commerce_inventory_migration, return_restock_context, support};

const OVERLAP: &str = "inventory.shipment_stock_return_overlap_unverified";

async fn connect(url: &str, schema: Option<&str>) -> DatabaseConnection {
    let mut options = ConnectOptions::new(url.to_owned());
    options
        .max_connections(1)
        .connect_timeout(Duration::from_secs(5));
    if let Some(schema) = schema {
        options.set_schema_search_path(schema);
    }
    let db = Database::connect(options)
        .await
        .expect("PostgreSQL test database");
    assert_eq!(db.get_database_backend(), DbBackend::Postgres);
    db
}

async fn sql(db: &DatabaseConnection, statement: &str, args: impl IntoIterator<Item = Value>) {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        statement,
        args,
    ))
    .await
    .expect(statement);
}

async fn setup(db: &DatabaseConnection) {
    // Only the owner identity columns read by the embedded Product lookup are needed.
    db.execute_unprepared(
        "CREATE TABLE products (id uuid PRIMARY KEY, tenant_id uuid NOT NULL);
         CREATE TABLE product_variants (
             id uuid PRIMARY KEY, tenant_id uuid NOT NULL, product_id uuid REFERENCES products(id),
             sku text, inventory_policy text NOT NULL
         )",
    )
    .await
    .unwrap();
    let schema = Schema::new(DbBackend::Postgres);
    let manager = SchemaManager::new(db);
    for table in [
        schema.create_table_from_entity(stock_location::Entity),
        schema.create_table_from_entity(inventory_item::Entity),
        schema.create_table_from_entity(inventory_level::Entity),
        schema.create_table_from_entity(reservation_item::Entity),
    ] {
        manager.create_table(table).await.unwrap();
    }
    for migration in [
        "m20261021_000024_create_inventory_return_restocks",
        "m20261101_000025_create_shipment_stock_proofs",
        "m20261101_000027_create_inventory_source_history",
    ] {
        commerce_inventory_migration(migration)
            .up(&manager)
            .await
            .unwrap();
    }
    rustok_outbox::SysEventsMigration
        .up(&manager)
        .await
        .unwrap();
}

struct Stock {
    tenant: Uuid,
    level_id: Uuid,
    restore: ShipmentStockBatch,
    returned: ReturnRestockLine,
}

impl Stock {
    async fn shipped(db: &DatabaseConnection, runtime: &InventoryShipmentRuntime) -> Self {
        let [
            tenant,
            product,
            variant,
            location,
            item,
            level_id,
            allocation,
            line_id,
        ] = std::array::from_fn(|_| Uuid::new_v4());
        sql(
            db,
            "INSERT INTO products (id, tenant_id) VALUES ($1, $2)",
            [product.into(), tenant.into()],
        )
        .await;
        sql(
            db,
            "INSERT INTO product_variants (id, tenant_id, product_id, inventory_policy)
                 VALUES ($1, $2, $3, 'deny')",
            [variant.into(), tenant.into(), product.into()],
        )
        .await;
        sql(
            db,
            "INSERT INTO stock_locations (id, tenant_id, metadata, created_at, updated_at)
                 VALUES ($1, $2, '{}', now(), now())",
            [location.into(), tenant.into()],
        )
        .await;
        sql(db, "INSERT INTO inventory_items (id, variant_id, requires_shipping, metadata, created_at, updated_at)
                 VALUES ($1, $2, true, '{}', now(), now())", [item.into(), variant.into()]).await;
        sql(db, "INSERT INTO inventory_levels (id, inventory_item_id, location_id, stocked_quantity,
                 reserved_quantity, incoming_quantity, updated_at) VALUES ($1, $2, $3, 5, 3, 0, now())",
            [level_id.into(), item.into(), location.into()]).await;
        sql(db, "INSERT INTO reservation_items (id, inventory_item_id, location_id, line_item_id,
                 quantity, metadata, created_at, updated_at) VALUES ($1, $2, $3, $4, 3, '{}', now(), now())",
            [allocation.into(), item.into(), location.into(), line_id.into()]).await;

        let mut restore = ShipmentStockBatch {
            order_id: Uuid::new_v4(),
            fulfillment_id: Uuid::new_v4(),
            lines: vec![ShipmentStockLine {
                fulfillment_item_id: Uuid::new_v4(),
                order_line_item_id: line_id,
                variant_id: Some(variant),
                fulfillment_quantity: 3,
                shipped_quantity: 0,
                delivered_quantity: 0,
                quantity: 3,
            }],
        };
        let context = support::shipment_context(tenant);
        runtime
            .validate(&context, &restore, ShipmentStockAction::Ship)
            .await
            .expect("the preparation probe succeeds");
        let txn = db.begin().await.unwrap();
        runtime
            .apply_in_tx(&txn, &context, &restore, ShipmentStockAction::Ship)
            .await
            .expect("native shipment consumes the allocation and creates the proof");
        txn.commit().await.unwrap();
        restore.lines[0].shipped_quantity = 3;
        restore.lines[0].delivered_quantity = 1;
        restore.lines[0].quantity = 2;
        Self {
            tenant,
            level_id,
            restore,
            returned: ReturnRestockLine {
                return_id: Uuid::new_v4(),
                return_item_id: Uuid::new_v4(),
                order_line_item_id: line_id,
                variant_id: Some(variant),
                quantity: 1,
            },
        }
    }

    async fn assert_state(
        &self,
        db: &DatabaseConnection,
        stocked: i32,
        restored: i32,
        receipt: bool,
    ) {
        let level = inventory_level::Entity::find_by_id(self.level_id)
            .one(db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (level.stocked_quantity, level.reserved_quantity),
            (stocked, 0)
        );
        let proof = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT shipped_quantity, restored_quantity FROM inventory_shipment_stock_proofs
             WHERE fulfillment_item_id = $1 AND tenant_id = $2",
                [
                    self.restore.lines[0].fulfillment_item_id.into(),
                    self.tenant.into(),
                ],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(proof.try_get::<i32>("", "shipped_quantity").unwrap(), 3);
        assert_eq!(
            proof.try_get::<i32>("", "restored_quantity").unwrap(),
            restored
        );
        let saved = ledger::Entity::find_by_id(self.returned.return_item_id)
            .one(db)
            .await
            .unwrap();
        assert_eq!(
            saved.map(|row| (row.tenant_id, row.quantity)),
            receipt.then_some((self.tenant, 1))
        );
        let count = rustok_outbox::SysEvents::find()
            .filter(rustok_outbox::entity::Column::TenantId.eq(self.tenant))
            .filter(rustok_outbox::entity::Column::EventType.eq("inventory.updated"))
            .count(db)
            .await
            .unwrap();
        assert_eq!(count, if stocked == 2 { 1 } else { 2 });
    }
}

async fn pid(conn: &impl ConnectionTrait) -> i32 {
    conn.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT pg_backend_pid() AS pid",
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get("", "pid")
    .unwrap()
}

async fn wait_for_lock(observer: &DatabaseConnection, waiter: i32, blocker: i32) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let blocked = observer
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT $1 = ANY(pg_blocking_pids($2)) AS blocked",
                    [blocker.into(), waiter.into()],
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<bool>("", "blocked")
                .unwrap();
            if blocked {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the competing operations must overlap on PostgreSQL");
}

fn restock_task(
    db: DatabaseConnection,
    tenant: Uuid,
    line: ReturnRestockLine,
) -> tokio::task::JoinHandle<Result<ReturnRestockOutcome, PortError>> {
    tokio::spawn(async move {
        let events = support::outbox_event_bus(&db);
        in_process_return_restock_port(db, events)
            .restock(return_restock_context(tenant, line.return_id), &[line])
            .await
    })
}

async fn restore(
    txn: &DatabaseTransaction,
    runtime: &InventoryShipmentRuntime,
    stock: &Stock,
) -> Result<(), PortError> {
    runtime
        .apply_in_tx(
            txn,
            &support::shipment_context(stock.tenant),
            &stock.restore,
            ShipmentStockAction::Restore,
        )
        .await
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via RUSTOK_COMMERCE_TEST_POSTGRES_URL"]
async fn postgres_shipment_restoration_and_return_restock_serialize_in_both_orders() {
    let url = std::env::var("RUSTOK_COMMERCE_TEST_POSTGRES_URL").expect("PostgreSQL test URL");
    let schema = format!("stock_overlap_{}", Uuid::new_v4().simple());
    let observer = connect(&url, None).await;
    observer
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let shipment_db = connect(&url, Some(&schema)).await;
    let return_db = connect(&url, Some(&schema)).await;
    let control_db = connect(&url, Some(&schema)).await;
    setup(&shipment_db).await;
    let runtime = InventoryShipmentRuntime::in_process(
        shipment_db.clone(),
        support::outbox_event_bus(&shipment_db),
    );
    let shipment_pid = pid(&shipment_db).await;
    let return_pid = pid(&return_db).await;

    let stock = Stock::shipped(&shipment_db, &runtime).await;
    stock.assert_state(&control_db, 2, 0, false).await;
    let txn = shipment_db.begin().await.unwrap();
    restore(&txn, &runtime, &stock)
        .await
        .expect("restore two undelivered units");
    let returning = restock_task(return_db.clone(), stock.tenant, stock.returned);
    wait_for_lock(&observer, return_pid, shipment_pid).await;
    stock.assert_state(&control_db, 2, 0, false).await;
    txn.commit().await.unwrap();
    let refusal = returning
        .await
        .unwrap()
        .expect_err("return must see the committed restoration");
    assert_eq!(refusal.code, OVERLAP);
    stock.assert_state(&control_db, 4, 2, false).await;

    let stock = Stock::shipped(&shipment_db, &runtime).await;
    stock.assert_state(&control_db, 2, 0, false).await;
    let gate = control_db.begin().await.unwrap();
    // Hold the receipt lookup after return restock has acquired the shared Inventory item lock.
    gate.execute_unprepared("LOCK TABLE inventory_return_restocks IN ACCESS EXCLUSIVE MODE")
        .await
        .unwrap();
    let returning = restock_task(return_db.clone(), stock.tenant, stock.returned);
    wait_for_lock(&observer, return_pid, pid(&gate).await).await;
    let restoring = {
        let db = shipment_db.clone();
        let runtime = runtime.clone();
        let batch = stock.restore.clone();
        let tenant = stock.tenant;
        tokio::spawn(async move {
            let txn = db.begin().await.unwrap();
            let result = runtime
                .apply_in_tx(
                    &txn,
                    &support::shipment_context(tenant),
                    &batch,
                    ShipmentStockAction::Restore,
                )
                .await;
            if result.is_err() {
                txn.rollback().await.unwrap();
            } else {
                txn.commit().await.unwrap();
            }
            result
        })
    };
    wait_for_lock(&observer, shipment_pid, return_pid).await;
    gate.commit().await.unwrap();
    let accepted = returning
        .await
        .unwrap()
        .expect("return wins the second race");
    assert_eq!(accepted.restocked, vec![(stock.returned.return_item_id, 1)]);
    let refusal = restoring
        .await
        .unwrap()
        .expect_err("restoration must see the committed return");
    assert_eq!(refusal.code, OVERLAP);
    stock.assert_state(&control_db, 3, 0, true).await;
    let replay = restock_task(return_db.clone(), stock.tenant, stock.returned)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        replay.already_restocked,
        vec![stock.returned.return_item_id]
    );
    stock.assert_state(&control_db, 3, 0, true).await;
    observer
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}
