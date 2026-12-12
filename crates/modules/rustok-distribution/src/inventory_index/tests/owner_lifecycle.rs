//! One PostgreSQL scenario from native Inventory writes through the registered Index listener.
use std::time::Duration;

use rustok_core::events::TransactionalEventBus;
use rustok_index::{
    FieldPath, IndexJobOperatorAuthority, IndexQuery, IndexQueryPort, IndexQueryScope,
    IndexReplayRunRequest, IndexReplayRunStatus, OrderDirection, OrderExpr, Pagination,
    PostgresIndexQueryPort, SharedIndexSchemaRegistry, materialize_postgres_index_replay_runtime,
};
use rustok_inventory::{
    BootstrapService, InventoryService,
    source_history::{InventoryBaselinePageRequest, InventorySourceHistory},
};
use rustok_outbox::{OutboxTransport, SysEvents, SysEventsMigration};
use sea_orm::EntityTrait;
use sea_orm_migration::MigrationTrait;

use super::*;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const SECOND: Uuid = Uuid::from_u128(31);

#[tokio::test]
#[ignore = "requires isolated RUSTOK_INVENTORY_INDEX_DATABASE_URL PostgreSQL database"]
async fn postgres_inventory_owner_baseline_replays_then_updates_and_deletes_stock() -> TestResult<()>
{
    let (db, schema) = postgres_database().await;
    let fixture = Fixture::empty(db.clone()).await;
    let outcome = exercise(&fixture).await;
    let cleanup = db
        .execute_unprepared(&format!("DROP SCHEMA \"{schema}\" CASCADE"))
        .await;
    outcome?;
    cleanup?;
    Ok(())
}

async fn exercise(fixture: &Fixture) -> TestResult<()> {
    let db = &fixture.db;
    let parent = Uuid::from_u128(4);
    let location = Uuid::from_u128(11);
    // Only Product identities are fixtures. Inventory and Index use their native migrations/APIs.
    db.execute_unprepared(&format!(
        "CREATE TABLE products (id UUID PRIMARY KEY, tenant_id UUID NOT NULL);
         CREATE TABLE product_variants (id UUID PRIMARY KEY, tenant_id UUID NOT NULL,
             product_id UUID NOT NULL REFERENCES products(id), sku TEXT, inventory_policy TEXT NOT NULL);
         INSERT INTO products VALUES ('{parent}', '{TENANT}');
         INSERT INTO product_variants VALUES
             ('{VARIANT}', '{TENANT}', '{parent}', 'sku-one', 'deny'),
             ('{SECOND}', '{TENANT}', '{parent}', 'sku-two', 'deny');"
    )).await?;
    let manager = SchemaManager::new(db);
    for migration in rustok_inventory::InventoryModule.migrations() {
        if matches!(
            migration.name(),
            "m20250130_000016_create_commerce_inventory"
                | "m20260411_000001_add_stock_location_translations"
                | "m20261021_000024_create_inventory_return_restocks"
                | "m20261101_000025_create_shipment_stock_proofs"
        ) {
            migration.up(&manager).await?;
        }
    }
    SysEventsMigration.up(&manager).await?;
    db.execute_unprepared(&format!(
        "INSERT INTO stock_locations (id, tenant_id, code) VALUES ('{location}', '{TENANT}', 'default');
         INSERT INTO inventory_items (id, variant_id, sku) VALUES
            ('{}', '{VARIANT}', 'sku-one'), ('{}', '{SECOND}', 'sku-two');
         INSERT INTO inventory_levels (id, inventory_item_id, location_id, stocked_quantity, reserved_quantity)
         VALUES ('{}', '{}', '{location}', 9, 2), ('{}', '{}', '{location}', 0, 0);",
        Uuid::from_u128(12), Uuid::from_u128(13), Uuid::from_u128(14),
        Uuid::from_u128(12), Uuid::from_u128(15), Uuid::from_u128(13),
    )).await?;

    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let history = InventorySourceHistory::new(db.clone());
    let owner = PortContext::new(
        TENANT.to_string(),
        PortActor::user(SERVICE.to_string()),
        "en",
        "m8-inventory",
    )
    .with_claim(Permission::INVENTORY_MANAGE.to_string())
    .with_idempotency_key("m8-inventory-baseline")
    .with_deadline(Duration::from_secs(10));
    assert!(!history.start_baseline(&owner, BASELINE).await?.active);
    let saved = history
        .advance_baseline(
            &owner,
            &events,
            InventoryBaselinePageRequest {
                baseline_id: BASELINE,
                page_id: Uuid::from_u128(16),
                after_variant_id: None,
                limit: 2,
            },
        )
        .await?;
    assert!(saved.active);
    assert_eq!(saved.record_count, 2);
    let activation = saved_envelope(db, BASELINE).await?;

    let mut extensions = fixture.extensions();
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
        .map_err(|_| "expected one registered listener")?;
    assert_eq!(handler.name(), "inventory_stock_index");
    handler.handle_contract(&activation).await?;
    handler.handle_contract(&activation).await?;

    let authority = IndexJobOperatorAuthority::authorize(
        TENANT,
        TENANT,
        SERVICE,
        &[Permission::MODULES_MANAGE],
    )?;
    let replay = |worker| -> TestResult<IndexReplayRunRequest> {
        IndexReplayRunRequest::new(
            TENANT,
            schema_ref()?,
            worker,
            1,
            1,
            1,
            Duration::from_secs(60),
        )?
        .for_job(BASELINE)
        .map_err(Into::into)
    };
    let runtime = materialize_postgres_index_replay_runtime(&mut extensions, db.clone())?
        .ok_or("missing first worker runtime")?;
    let first = runtime
        .run_operator(authority, replay("first")?, || false)
        .await?;
    assert_eq!(
        (first.job_id(), first.status()),
        (Some(BASELINE), IndexReplayRunStatus::Yielded)
    );
    assert_eq!(fixture.inbox_count().await, 1);
    drop(runtime);
    drop(extensions);
    let mut extensions = fixture.extensions();
    let runtime = materialize_postgres_index_replay_runtime(&mut extensions, db.clone())?
        .ok_or("missing restarted worker runtime")?;
    let resumed = runtime
        .run_operator(authority, replay("resumed")?, || false)
        .await?;
    assert_eq!(
        (resumed.job_id(), resumed.status()),
        (Some(BASELINE), IndexReplayRunStatus::Complete)
    );
    let duplicate = runtime
        .run_operator(authority, replay("third")?, || false)
        .await?;
    assert_eq!(duplicate.status(), IndexReplayRunStatus::AlreadyComplete);
    assert_eq!(fixture.inbox_count().await, 2);

    let port = PostgresIndexQueryPort::new(
        db.clone(),
        extensions
            .get::<SharedIndexSchemaRegistry>()
            .ok_or("missing stock schema")?
            .shared(),
    );
    assert_stock(&port, &[(SECOND, 0), (VARIANT, 7)]).await?;

    InventoryService::new(db.clone(), events.clone())
        .set_variant_quantity(TENANT, SERVICE, VARIANT, 3)
        .await?;
    let mut current = history.load(&owner, BASELINE, &[VARIANT]).await?;
    let row = current.pop().ok_or("missing current stock in Inventory")?;
    assert_eq!((row.source_version, row.available), (2, 3));
    let changed = saved_envelope(db, row.change_id).await?;
    fixture.authority.revoked.store(true, Ordering::SeqCst);
    assert!(handler.handle_contract(&changed).await.is_err());
    assert_stock(&port, &[(SECOND, 0), (VARIANT, 7)]).await?;
    fixture.authority.revoked.store(false, Ordering::SeqCst);
    handler.handle_contract(&changed).await?;
    handler.handle_contract(&changed).await?;
    assert_stock(&port, &[(SECOND, 0), (VARIANT, row.available)]).await?;
    assert_eq!(fixture.inbox_count().await, 3);

    let tx = db.begin().await?;
    BootstrapService::delete_records_for_variants_in_tx(&tx, &events, TENANT, SERVICE, &[SECOND])
        .await?;
    tx.commit().await?;
    let mut current = history.load(&owner, BASELINE, &[SECOND]).await?;
    let tombstone = current.pop().ok_or("missing retained owner tombstone")?;
    assert!(tombstone.deleted);
    assert_eq!(tombstone.source_version, 2);
    let deleted = saved_envelope(db, tombstone.change_id).await?;
    handler.handle_contract(&deleted).await?;
    handler.handle_contract(&deleted).await?;
    assert_stock(&port, &[(VARIANT, row.available)]).await?;
    assert_eq!(fixture.inbox_count().await, 4);
    Ok(())
}

async fn saved_envelope(db: &DatabaseConnection, id: Uuid) -> TestResult<ContractEventEnvelope> {
    let event = SysEvents::find_by_id(id)
        .one(db)
        .await?
        .ok_or("missing owner event in Outbox")?;
    let envelope: ContractEventEnvelope = serde_json::from_value(event.payload)?;
    assert_eq!(envelope.id(), id);
    Ok(envelope)
}

async fn assert_stock(port: &PostgresIndexQueryPort, expected: &[(Uuid, i64)]) -> TestResult<()> {
    let available = FieldPath::new(FieldName::new("available")?);
    let page = port
        .execute_query(IndexQuery {
            scope: IndexQueryScope {
                tenant_id: TENANT,
                locale: None,
            },
            schema: schema_ref()?,
            fields: vec![available.clone()],
            filter: None,
            order_by: vec![OrderExpr {
                field: available,
                direction: OrderDirection::Asc,
            }],
            pagination: Pagination::Cursor {
                first: 2,
                after: None,
            },
            include_exact_count: true,
        })
        .await?;
    assert_eq!(page.exact_count, Some(expected.len() as u64));
    assert!(!page.has_more);
    let items: Vec<_> = page
        .items
        .into_iter()
        .map(|item| (item.entity_id, item.fields[0].value.clone()))
        .collect();
    assert_eq!(
        items,
        expected
            .iter()
            .map(|(id, amount)| (*id, IndexValue::Integer(*amount)))
            .collect::<Vec<_>>()
    );
    Ok(())
}
