//! Large, bounded warehouse edit through native Inventory, Events and scoped Index admission.
use std::{collections::BTreeSet, time::Instant};

use rustok_core::events::ContractEventPayload;
use rustok_inventory::source_history::{MAX_LOCATION_VISIBILITY_VARIANTS, MAX_SOURCE_PAGE};

use crate::inventory_index::{
    ChannelStockRefresh, channel_stock_index_schema, configure_channel_stock_events,
    refresh_channel_stock_index, register_channel_stock_query_admission,
};

use super::*;

const WAREHOUSE: Uuid = Uuid::from_u128(0x881);
const OVER_LIMIT: Uuid = Uuid::from_u128(0x882);
const ALPHA: Uuid = Uuid::from_u128(0x883);
const BETA: Uuid = Uuid::from_u128(0x884);
const DESTINATION: Uuid = Uuid::from_u128(0x885);
const PRODUCT: Uuid = Uuid::from_u128(0x886);

fn sku(n: usize) -> Uuid {
    Uuid::from_u128((1_u128 << 96) | n as u128)
}

#[tokio::test]
#[ignore = "requires isolated RUSTOK_INVENTORY_INDEX_DATABASE_URL PostgreSQL database"]
async fn postgres_large_warehouse_edit_commits_all_pages_and_events_or_none() -> TestResult<()> {
    let (db, schema) = postgres_database().await;
    let fixture = Fixture::empty(db.clone()).await;
    let outcome = exercise(&fixture).await;
    let cleanup = db
        .execute_unprepared(&format!(r#"DROP SCHEMA "{schema}" CASCADE"#))
        .await;
    outcome?;
    cleanup?;
    Ok(())
}

async fn exercise(fixture: &Fixture) -> TestResult<()> {
    let db = &fixture.db;
    let affected = MAX_LOCATION_VISIBILITY_VARIANTS;
    let total = affected + 1;
    seed(db, affected, total).await?;
    let owner = PortContext::new(
        TENANT.to_string(),
        PortActor::user(SERVICE.to_string()),
        "en",
        "m8-warehouse-fanout",
    )
    .with_claim(Permission::INVENTORY_MANAGE.to_string())
    .with_idempotency_key("m8-warehouse-fanout")
    .with_deadline(Duration::from_secs(30));
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let history = InventorySourceHistory::new(
        rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
            rustok_product::in_process_product_variant_inventory_transaction_port(),
        ),
        db.clone(),
    );
    let mut baseline = history.start_baseline(&owner, BASELINE).await?;
    for page in 0..total.div_ceil(MAX_SOURCE_PAGE) {
        baseline = history
            .advance_baseline(
                &owner,
                &events,
                InventoryBaselinePageRequest {
                    baseline_id: BASELINE,
                    page_id: Uuid::from_u128(0x900 + page as u128),
                    after_variant_id: baseline.after_variant_id,
                    limit: MAX_SOURCE_PAGE,
                },
            )
            .await?;
    }
    assert!(baseline.active);
    assert_eq!(baseline.record_count, total as u64);

    let keys = (1..=total).map(sku).collect::<Vec<_>>();
    for page in keys.chunks(MAX_SOURCE_PAGE) {
        refresh_channel_stock_index(
            db,
            ChannelStockRefresh {
                context: owner.clone().with_channel("alpha"),
                channel_id: ALPHA,
                baseline_id: BASELINE,
                variants: page.to_vec(),
                index_storage_id: DESTINATION,
            },
        )
        .await?;
    }
    // Do not rely on auto-analyze firing during a fresh disposable fixture.
    db.execute_unprepared(
        "ANALYZE index_entities, inventory_source_records, inventory_source_changes,
         inventory_source_baselines, inventory_source_baseline_pages, stock_locations,
         inventory_items, inventory_levels, product_variants, products, channels",
    )
    .await?;
    let schema = channel_stock_index_schema()?.reference;
    let mut registry = SchemaRegistry::new();
    registry.register_batch([channel_stock_index_schema()?])?;
    let mut admission = PostgresIndexQueryAdmissionCatalog::new();
    register_channel_stock_query_admission(&mut admission)?;
    let port = PostgresIndexQueryPort::with_admissions(db.clone(), Arc::new(registry), admission);

    let outbox_before = SysEvents::find().count(db).await?;
    let edit = |location_id| StockLocationChannelVisibilityChange {
        location_id,
        expected_channels: vec![],
        allowed_channels: vec!["beta".to_owned()],
    };
    assert!(matches!(
        history
            .set_location_channel_visibility(&owner, &events, edit(OVER_LIMIT))
            .await,
        Err(InventorySourceError::LimitExceeded),
    ));
    assert_local_channels(db, OVER_LIMIT, None).await?;

    // Fail in the last page, after earlier pages have issued durable writes.
    let late = sku(affected);
    db.execute_unprepared(&format!(
        "ALTER TABLE inventory_source_records ADD CONSTRAINT fixture_block_last_page
         CHECK (variant_id <> '{late}' OR source_version = 1)"
    ))
    .await?;
    assert!(matches!(
        history
            .set_location_channel_visibility(&owner, &events, edit(WAREHOUSE))
            .await,
        Err(InventorySourceError::Database(_)),
    ));
    assert_eq!(SysEvents::find().count(db).await?, outbox_before);
    assert_local_channels(db, WAREHOUSE, None).await?;
    assert_eq!(
        count_scope(&port, &schema, ALPHA, false).await?,
        total as u64
    );
    for page in keys.chunks(MAX_SOURCE_PAGE) {
        let originals = history.load(&owner, BASELINE, page).await?;
        assert!(originals.iter().all(|row| row.source_version == 1));
    }
    db.execute_unprepared(
        "ALTER TABLE inventory_source_records DROP CONSTRAINT fixture_block_last_page",
    )
    .await?;

    let started = Instant::now();
    let changed = history
        .set_location_channel_visibility(&owner, &events, edit(WAREHOUSE))
        .await?;
    let edit_elapsed = started.elapsed();
    assert!(changed.changed);
    assert_eq!(changed.invalidated_variants, affected);
    assert_local_channels(db, WAREHOUSE, Some(serde_json::json!(["beta"]))).await?;
    assert_eq!(
        SysEvents::find().count(db).await?,
        outbox_before + affected as u64
    );
    // Before delivery, all old positive alpha rows for this warehouse are
    // inadmissible. The unaffected SKU keeps its old, still-current row.
    assert_eq!(count_scope(&port, &schema, ALPHA, false).await?, 1);
    assert_eq!(count_scope(&port, &schema, ALPHA, true).await?, 0);

    let retry = history
        .set_location_channel_visibility(&owner, &events, edit(WAREHOUSE))
        .await?;
    assert!(!retry.changed);
    assert_eq!(retry.invalidated_variants, 0);
    assert_eq!(
        SysEvents::find().count(db).await?,
        outbox_before + affected as u64
    );

    let mut extensions = fixture.extensions();
    configure_channel_stock_events(
        &mut extensions,
        db,
        &serde_json::json!([{
            "tenant_id": TENANT,
            "index_storage_id": DESTINATION,
            "channels": [{"id": ALPHA, "slug": "alpha"}, {"id": BETA, "slug": "beta"}],
        }])
        .to_string(),
    )?;
    let mut listeners = ModuleEventListenerRegistry::new();
    IndexModule.register_event_listeners(
        &mut listeners,
        &ModuleEventListenerContext {
            db: db.clone(),
            extensions: &extensions,
        },
    );
    let [handler]: [Arc<dyn EventHandler>; 1] = listeners
        .into_handlers()
        .try_into()
        .map_err(|_| "expected the registered Inventory listener")?;
    let mut delivered = BTreeSet::new();
    let mut replay = None;
    let delivery_started = Instant::now();
    for page in keys.chunks(MAX_SOURCE_PAGE) {
        for row in history.load(&owner, BASELINE, page).await? {
            if row.variant_id == sku(total) {
                assert_eq!((row.source_version, row.available), (1, 3));
                continue;
            }
            assert_eq!((row.source_version, row.available), (2, 7));
            let envelope = saved_envelope(db, row.change_id).await?;
            assert_eq!(envelope.tenant_id(), TENANT);
            assert!(matches!(
                envelope.payload()?,
                ContractEventPayload::InventorySource(InventorySourceEvent::Changed {
                    baseline_id, variant_id, source_version: 2,
                }) if *baseline_id == BASELINE && *variant_id == row.variant_id
            ));
            assert!(delivered.insert(row.variant_id));
            handler.handle_contract(&envelope).await?;
            replay = Some(envelope);
        }
    }
    assert_eq!(delivered.len(), affected);
    assert_eq!(count_scope(&port, &schema, ALPHA, false).await?, 1);
    assert_eq!(
        count_scope(&port, &schema, ALPHA, true).await?,
        affected as u64
    );
    assert_eq!(
        count_scope(&port, &schema, BETA, false).await?,
        affected as u64
    );
    let receipts = fixture.inbox_count().await;
    handler
        .handle_contract(&replay.ok_or("missing emitted fact")?)
        .await?;
    assert_eq!(fixture.inbox_count().await, receipts);
    report(affected, edit_elapsed, delivery_started.elapsed());
    Ok(())
}

#[allow(
    clippy::print_stdout,
    reason = "broad stand runner retains the warehouse timings"
)]
fn report(affected: usize, edit: Duration, delivery: Duration) {
    println!(
        "M8_WAREHOUSE_FANOUT variants={affected} edit_ms={} scoped_delivery_ms={}",
        edit.as_millis(),
        delivery.as_millis()
    );
}

async fn assert_local_channels(
    db: &DatabaseConnection,
    location: Uuid,
    expected: Option<serde_json::Value>,
) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT metadata #> '{channel_visibility,allowed_channel_slugs}' AS channels
         FROM stock_locations WHERE tenant_id = $1 AND id = $2",
            [TENANT.into(), location.into()],
        ))
        .await?
        .ok_or("missing warehouse")?;
    assert_eq!(
        row.try_get::<Option<serde_json::Value>>("", "channels")?,
        expected
    );
    Ok(())
}

async fn count_scope(
    port: &PostgresIndexQueryPort,
    schema: &SchemaRef,
    channel: Uuid,
    zero: bool,
) -> TestResult<u64> {
    let available = FieldPath::new(FieldName::new("available")?);
    let quantity = if zero {
        FilterExpr::Eq(available.clone(), IndexValue::Integer(0))
    } else {
        FilterExpr::Gt(available.clone(), IndexValue::Integer(0))
    };
    let page = port
        .execute_query(IndexQuery {
            scope: IndexQueryScope {
                tenant_id: TENANT,
                locale: None,
            },
            schema: schema.clone(),
            fields: vec![available],
            filter: Some(FilterExpr::And(vec![
                FilterExpr::Eq(
                    FieldPath::new(FieldName::new("channel_id")?),
                    IndexValue::Uuid(channel),
                ),
                quantity,
            ])),
            order_by: Vec::new(),
            pagination: Pagination::Cursor {
                first: 1,
                after: None,
            },
            include_exact_count: true,
        })
        .await?;
    page.exact_count
        .ok_or_else(|| "missing exact channel stock count".into())
}

async fn seed(db: &DatabaseConnection, affected: usize, total: usize) -> TestResult<()> {
    db.execute_unprepared(&format!(
        "CREATE TABLE products (id UUID PRIMARY KEY, tenant_id UUID NOT NULL);
         CREATE TABLE product_variants (id UUID PRIMARY KEY, tenant_id UUID NOT NULL,
             product_id UUID NOT NULL REFERENCES products(id), sku TEXT, inventory_policy TEXT NOT NULL);
         INSERT INTO products VALUES ('{PRODUCT}', '{TENANT}');"
    )).await?;
    migrate_inventory_owner(db).await?;
    let manager = SchemaManager::new(db);
    let migration = rustok_channel::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20260325_000001_create_channels")
        .ok_or("missing Channel storage migration")?;
    migration.up(&manager).await?;
    db.execute_unprepared(&format!(r#"
        BEGIN;
        INSERT INTO channels (id, tenant_id, slug, name) VALUES
            ('{ALPHA}', '{TENANT}', 'alpha', 'Alpha'), ('{BETA}', '{TENANT}', 'beta', 'Beta');
        INSERT INTO index_storage_identity (singleton, storage_id) VALUES (true, '{DESTINATION}');
        INSERT INTO stock_locations (id, tenant_id, code) VALUES
            ('{WAREHOUSE}', '{TENANT}', 'primary'), ('{OVER_LIMIT}', '{TENANT}', 'overflow');
        CREATE TEMP TABLE warehouse_fixture ON COMMIT DROP AS
            SELECT n,
                   ('00000001-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS variant_id,
                   ('00000002-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS item_id,
                   ('00000003-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS primary_level_id,
                   ('00000004-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS overflow_level_id
            FROM generate_series(1, {total}) n;
        INSERT INTO product_variants SELECT variant_id, '{TENANT}', '{PRODUCT}', 'fanout-' || n, 'deny'
            FROM warehouse_fixture;
        INSERT INTO inventory_items (id, variant_id, sku)
            SELECT item_id, variant_id, 'fanout-' || n FROM warehouse_fixture;
        INSERT INTO inventory_levels (id, inventory_item_id, location_id, stocked_quantity, reserved_quantity)
            SELECT primary_level_id, item_id, '{WAREHOUSE}', 9, 2 FROM warehouse_fixture WHERE n <= {affected};
        INSERT INTO inventory_levels (id, inventory_item_id, location_id, stocked_quantity, reserved_quantity)
            SELECT overflow_level_id, item_id, '{OVER_LIMIT}', CASE WHEN n = {total} THEN 3 ELSE 0 END, 0
            FROM warehouse_fixture;
        COMMIT;
    "#)).await?;
    Ok(())
}
