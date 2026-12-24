//! One PostgreSQL scenario from native Inventory writes through the registered Index listener.
use std::{collections::BTreeMap, time::Duration};

use rustok_core::events::TransactionalEventBus;
use rustok_index::{
    CursorCodec, EntityName, FieldCardinality, FieldPath, FilterExpr, IndexField,
    IndexJobOperatorAuthority, IndexLink, IndexLinkValue, IndexQuery, IndexQueryPort,
    IndexQueryScope, IndexRecord, IndexReplayRunRequest, IndexReplayRunStatus, IndexSchema,
    IndexValueType, LinkCardinality, LinkName, LinkedEntityKey, LocaleMode, ModuleName,
    MutationDelivery, OrderDirection, OrderExpr, Pagination, PostgresIndexQueryAdmissionCatalog,
    PostgresIndexQueryPort, PostgresMutationStore, PostgresSchemaRegistrationStore, SchemaRef,
    SchemaRegistry, SchemaVersion, SharedIndexSchemaRegistry,
    materialize_postgres_index_replay_runtime,
};
use rustok_inventory::{
    BootstrapService, InventoryService,
    services::load_available_inventory_by_variant_for_public_channel,
    source_history::{
        InventoryBaselinePageRequest, InventorySourceError, InventorySourceHistory,
        StockLocationChannelVisibilityChange,
    },
};
use rustok_outbox::{OutboxTransport, SysEvents, SysEventsMigration};
use rustok_test_utils::{
    postgres_fixture::{PostgresDatabase, with_postgres_databases},
    unique_postgres_database_name,
};
use sea_orm::{EntityTrait, PaginatorTrait};
use sea_orm_migration::MigrationTrait;

use super::*;

#[path = "channel_projection_lifecycle.rs"]
mod channel_projection_lifecycle;
#[path = "warehouse_fanout.rs"]
mod warehouse_fanout;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const SECOND: Uuid = Uuid::from_u128(31);
const PRODUCT_A: Uuid = Uuid::from_u128(4);
const PRODUCT_B: Uuid = Uuid::from_u128(40);

#[tokio::test]
#[ignore = "requires isolated RUSTOK_INVENTORY_INDEX_DATABASE_URL PostgreSQL database"]
async fn postgres_inventory_owner_baseline_replays_then_updates_and_deletes_stock() -> TestResult<()>
{
    let url = std::env::var("RUSTOK_INVENTORY_INDEX_DATABASE_URL")?;
    let owner_name = unique_postgres_database_name("inventory_index_owner");
    let destination_name = unique_postgres_database_name("inventory_index_destination");
    with_postgres_databases(
        &url,
        [&owner_name, &destination_name],
        |[owner, destination]| async move {
            let db = owner.connect_single_session().await?;
            let schema = format!("inventory_index_{}", Uuid::new_v4().simple());
            db.execute_unprepared(&format!(
                "CREATE SCHEMA \"{schema}\"; SET search_path TO \"{schema}\""
            ))
            .await?;
            let fixture = Fixture::empty(db).await;
            let target = destination.connection();
            exercise(&fixture, &schema, &owner, &target).await
        },
    )
    .await?;
    Ok(())
}

async fn exercise(
    fixture: &Fixture,
    schema: &str,
    owner_fixture: &PostgresDatabase,
    target: &DatabaseConnection,
) -> TestResult<()> {
    let db = &fixture.db;
    let location = Uuid::from_u128(11);
    // Only Product identities are fixtures. Inventory and Index use their native migrations/APIs.
    db.execute_unprepared(&format!(
        "CREATE TABLE products (id UUID PRIMARY KEY, tenant_id UUID NOT NULL);
         CREATE TABLE product_variants (id UUID PRIMARY KEY, tenant_id UUID NOT NULL,
             product_id UUID NOT NULL REFERENCES products(id), sku TEXT, inventory_policy TEXT NOT NULL);
         INSERT INTO products VALUES ('{PRODUCT_A}', '{TENANT}'), ('{PRODUCT_B}', '{TENANT}');
         INSERT INTO product_variants VALUES
             ('{VARIANT}', '{TENANT}', '{PRODUCT_A}', 'sku-one', 'deny'),
             ('{SECOND}', '{TENANT}', '{PRODUCT_B}', 'sku-two', 'deny');"
    )).await?;
    migrate_inventory_owner(db).await?;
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
    let history = InventorySourceHistory::new(
        rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
            rustok_product::in_process_product_variant_inventory_transaction_port(),
        ),
        db.clone(),
    );
    let owner = PortContext::new(
        TENANT.to_string(),
        PortActor::user(SERVICE.to_string()),
        "en",
        "m8-inventory",
    )
    .with_claim(Permission::INVENTORY_MANAGE.to_string())
    .with_idempotency_key("m8-inventory-baseline")
    .with_deadline(Duration::from_secs(10));
    let inventory = InventoryService::new(
        rustok_inventory::InventoryProductAvailabilityRuntime::from_native_ports(
            rustok_product::in_process_product_inventory_reference_ports(&db),
        ),
        db.clone(),
        events.clone(),
    );
    assert_zero_quantity_reads_do_not_wait(db, schema, owner_fixture, &inventory, &owner).await?;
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

    let schemas = extensions
        .get::<SharedIndexSchemaRegistry>()
        .ok_or("missing stock schema")?
        .shared();
    let raw = PostgresIndexQueryPort::new(db.clone(), Arc::clone(&schemas));
    let (port, product_query) = stock_product_query(db).await?;
    let initial_inbox_count = fixture.inbox_count().await;
    assert_stock(&port, &[(SECOND, 0), (VARIANT, 7)]).await?;
    assert_product_pages(&port, &product_query, &[(PRODUCT_B, 0), (PRODUCT_A, 7)]).await?;
    let mut high_stock = product_query.clone();
    high_stock.filter = Some(stock_at_least(LinkName::new("stock")?, 5)?);
    assert_product_pages(&port, &high_stock, &[(PRODUCT_A, 7)]).await?;

    // Even a complete copy of the owner rows in a temporary table is not a
    // current stock witness from the selected schema.
    db.execute_unprepared(
        "CREATE TEMP TABLE inventory_source_records AS TABLE inventory_source_records",
    )
    .await?;
    assert_product_pages(&port, &product_query, &[]).await?;
    db.execute_unprepared("DROP TABLE pg_temp.inventory_source_records")
        .await?;

    // A matching revision alone is insufficient when the saved quantity is wrong.
    for (amount, expected) in [
        (99, &[(PRODUCT_B, 0)][..]),
        (7, &[(PRODUCT_B, 0), (PRODUCT_A, 7)][..]),
    ] {
        db.execute_unprepared(&format!(
            "UPDATE index_entities SET payload = jsonb_set(payload, '{{available,value}}', '{amount}')
             WHERE module_name = 'rustok-inventory' AND entity_id = '{VARIANT}'"
        )).await?;
        assert_product_pages(&port, &product_query, expected).await?;
    }

    inventory
        .set_variant_quantity(TENANT, SERVICE, VARIANT, 3)
        .await?;
    let mut current = history.load(&owner, BASELINE, &[VARIANT]).await?;
    let row = current.pop().ok_or("missing current stock in Inventory")?;
    assert_eq!((row.source_version, row.available), (2, 3));
    let changed = saved_envelope(db, row.change_id).await?;
    fixture.authority.revoked.store(true, Ordering::SeqCst);
    assert!(handler.handle_contract(&changed).await.is_err());
    // The old Index row still exists, but must not affect either page or count.
    assert_stock(&raw, &[(SECOND, 0), (VARIANT, 7)]).await?;
    assert_stock(&port, &[(SECOND, 0)]).await?;
    assert_product_pages(&port, &product_query, &[(PRODUCT_B, 0)]).await?;
    assert_product_pages(&port, &high_stock, &[]).await?;
    fixture.authority.revoked.store(false, Ordering::SeqCst);
    handler.handle_contract(&changed).await?;
    handler.handle_contract(&changed).await?;
    assert_stock(&port, &[(SECOND, 0), (VARIANT, row.available)]).await?;
    assert_product_pages(
        &port,
        &product_query,
        &[(PRODUCT_B, 0), (PRODUCT_A, row.available)],
    )
    .await?;
    assert_product_pages(&port, &high_stock, &[]).await?;
    assert_eq!(fixture.inbox_count().await, initial_inbox_count + 1);

    let route_change = StockLocationChannelVisibilityChange {
        location_id: location,
        expected_channels: vec![],
        allowed_channels: vec!["beta".to_owned()],
    };
    let inventory_product =
        rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
            rustok_product::in_process_product_variant_inventory_transaction_port(),
        );
    let local_quantity = |channel: &'static str| {
        load_available_inventory_by_variant_for_public_channel(
            db,
            TENANT,
            &[VARIANT],
            Some(channel),
            &inventory_product,
        )
    };
    assert_eq!(
        local_quantity("alpha").await?[&VARIANT],
        row.available as i32
    );
    let before = history.load(&owner, BASELINE, &[VARIANT, SECOND]).await?;
    let incapable =
        TransactionalEventBus::new(Arc::new(rustok_core::events::MemoryTransport::new()));
    assert!(matches!(
        history
            .set_location_channel_visibility(&owner, &incapable, route_change.clone())
            .await,
        Err(InventorySourceError::PublicationUnavailable)
    ));
    assert_eq!(
        history.load(&owner, BASELINE, &[VARIANT, SECOND]).await?,
        before
    );
    assert_eq!(
        local_quantity("alpha").await?[&VARIANT],
        row.available as i32
    );

    // The first affected Variant has already enqueued its event when the
    // second write fails. Neither that event nor the edit may survive.
    let outbox_count = SysEvents::find().count(db).await?;
    db.execute_unprepared(&format!(
        "ALTER TABLE inventory_source_records ADD CONSTRAINT fixture_block_second_route
         CHECK (variant_id <> '{SECOND}' OR source_version <> 2)"
    ))
    .await?;
    assert!(matches!(
        history
            .set_location_channel_visibility(&owner, &events, route_change.clone())
            .await,
        Err(InventorySourceError::Database(_))
    ));
    assert_eq!(SysEvents::find().count(db).await?, outbox_count);
    assert_eq!(
        history.load(&owner, BASELINE, &[VARIANT, SECOND]).await?,
        before
    );
    assert_eq!(
        local_quantity("alpha").await?[&VARIANT],
        row.available as i32
    );
    db.execute_unprepared(
        "ALTER TABLE inventory_source_records DROP CONSTRAINT fixture_block_second_route",
    )
    .await?;

    let outcome = history
        .set_location_channel_visibility(&owner, &events, route_change.clone())
        .await?;
    assert!(outcome.changed);
    assert_eq!(outcome.invalidated_variants, 2);
    assert_eq!(local_quantity("alpha").await?[&VARIANT], 0);
    assert_eq!(
        local_quantity("beta").await?[&VARIANT],
        row.available as i32
    );
    let retry = history
        .set_location_channel_visibility(&owner, &events, route_change)
        .await?;
    assert!(!retry.changed);
    assert_eq!(retry.invalidated_variants, 0);
    assert!(matches!(
        history
            .set_location_channel_visibility(
                &owner,
                &events,
                StockLocationChannelVisibilityChange {
                    location_id: location,
                    expected_channels: vec![],
                    allowed_channels: vec!["alpha".to_owned()],
                }
            )
            .await,
        Err(InventorySourceError::Conflict)
    ));
    let routed = history.load(&owner, BASELINE, &[VARIANT, SECOND]).await?;
    assert_stock(&raw, &[(SECOND, 0), (VARIANT, row.available)]).await?;
    assert_product_pages(&port, &product_query, &[]).await?;
    for (old, current) in before.iter().zip(routed) {
        assert_eq!(current.variant_id, old.variant_id);
        assert_eq!(current.source_version, old.source_version + 1);
        assert_eq!(current.available, old.available);
        let envelope = saved_envelope(db, current.change_id).await?;
        handler.handle_contract(&envelope).await?;
        handler.handle_contract(&envelope).await?;
    }
    assert_product_pages(
        &port,
        &product_query,
        &[(PRODUCT_B, 0), (PRODUCT_A, row.available)],
    )
    .await?;
    assert_eq!(fixture.inbox_count().await, initial_inbox_count + 3);

    let tx = db.begin().await?;
    BootstrapService::delete_records_for_variants_in_tx(
        &tx,
        &events,
        TENANT,
        SERVICE,
        &[SECOND],
        &rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
            rustok_product::in_process_product_variant_inventory_transaction_port(),
        ),
    )
    .await?;
    tx.commit().await?;
    let mut current = history.load(&owner, BASELINE, &[SECOND]).await?;
    let tombstone = current.pop().ok_or("missing retained owner tombstone")?;
    assert!(tombstone.deleted);
    assert_eq!(tombstone.source_version, 3);
    let deleted = saved_envelope(db, tombstone.change_id).await?;
    assert_stock(&raw, &[(SECOND, 0), (VARIANT, row.available)]).await?;
    assert_product_pages(&port, &product_query, &[(PRODUCT_A, row.available)]).await?;
    handler.handle_contract(&deleted).await?;
    handler.handle_contract(&deleted).await?;
    assert_stock(&port, &[(VARIANT, row.available)]).await?;
    assert_product_pages(&port, &product_query, &[(PRODUCT_A, row.available)]).await?;
    assert_eq!(fixture.inbox_count().await, initial_inbox_count + 4);
    channel_projection_lifecycle::exercise(
        fixture,
        owner_fixture,
        target,
        &history,
        &owner,
        &events,
        location,
        row.available,
    )
    .await?;
    Ok(())
}

async fn assert_zero_quantity_reads_do_not_wait(
    db: &DatabaseConnection,
    schema: &str,
    owner_fixture: &PostgresDatabase,
    inventory: &InventoryService,
    owner: &PortContext,
) -> TestResult<()> {
    let outbox_before = SysEvents::find().count(db).await?;
    // Hold owner locks from a separate session; the scenario pool has one connection.
    let locker = owner_fixture.connect_single_session().await?;
    let lock = locker.begin().await?;
    lock.execute_unprepared(&format!(
        "SET LOCAL search_path TO \"{schema}\";
         SELECT id FROM product_variants WHERE id = '{VARIANT}' FOR UPDATE;
         SELECT id FROM inventory_items WHERE variant_id = '{VARIANT}' FOR UPDATE;"
    ))
    .await?;

    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let reserved = inventory.reserve(owner, VARIANT, 0).await?;
        let released = inventory
            .release_reservation_quantity(owner, VARIANT, 0)
            .await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((reserved, released))
    })
    .await;
    lock.rollback().await?;
    let (reserved, released) = result??;
    assert_eq!(
        (
            reserved.reserved_quantity,
            reserved.available_quantity,
            reserved.in_stock
        ),
        (0, 7, true)
    );
    assert_eq!(
        (
            released.released_quantity,
            released.available_quantity,
            released.in_stock
        ),
        (0, 7, true)
    );
    assert_eq!(SysEvents::find().count(db).await?, outbox_before);
    Ok(())
}

async fn migrate_inventory_owner(db: &DatabaseConnection) -> TestResult<()> {
    let manager = SchemaManager::new(db);
    for migration in rustok_inventory::InventoryModule.migrations() {
        if matches!(
            migration.name(),
            "m20250130_000016_create_commerce_inventory"
                | "m20260411_000001_add_stock_location_translations"
                | "m20261021_000024_create_inventory_return_restocks"
                | "m20261101_000025_create_shipment_stock_proofs"
                | "m20261212_000029_index_stock_location_refresh_fanout"
                | "m20261212_000030_create_channel_stock_backfills"
        ) {
            migration.up(&manager).await?;
        }
    }
    SysEventsMigration.up(&manager).await?;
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

// Disposable Product roots link to actual Inventory projections. No installed
// Product schema or storefront policy participates in this comparison.
async fn stock_product_query(
    db: &DatabaseConnection,
) -> TestResult<(PostgresIndexQueryPort, IndexQuery)> {
    let root = SchemaRef {
        module: ModuleName::new("m8-inventory-comparison")?,
        entity: EntityName::new("product")?,
        version: SchemaVersion::INITIAL,
    };
    let stock = schema_ref()?;
    let link = LinkName::new("stock")?;
    let id = FieldName::new("id")?;
    let schema = IndexSchema {
        reference: root.clone(),
        locale_mode: LocaleMode::None,
        fields: vec![IndexField {
            name: id.clone(),
            value_type: IndexValueType::Uuid,
            cardinality: FieldCardinality::One,
            nullable: false,
            selectable: true,
            filterable: true,
            sortable: true,
        }],
        links: vec![IndexLink {
            name: link.clone(),
            source_fields: vec![id.clone()],
            target_schema: stock.clone(),
            target_fields: vec![FieldName::new("product_id")?],
            cardinality: LinkCardinality::Many,
        }],
    };
    let mut schemas = SchemaRegistry::new();
    schemas.register_batch([schema.clone(), stock_schema()?])?;
    PostgresSchemaRegistrationStore::new(db.clone())
        .register(TENANT, &schema)
        .await?;
    let store = PostgresMutationStore::new(db.clone());
    for (product, variant) in [(PRODUCT_A, VARIANT), (PRODUCT_B, SECOND)] {
        store
            .apply(
                &schemas,
                &MutationDelivery::from_event(
                    "m8-stock-comparison",
                    IndexMutation::Upsert {
                        event_id: Uuid::new_v4(),
                        record: IndexRecord {
                            key: EntityKey {
                                tenant_id: TENANT,
                                schema: root.clone(),
                                entity_id: product,
                                locale: None,
                            },
                            source_version: 1,
                            fields: BTreeMap::from([(id.clone(), IndexValue::Uuid(product))]),
                            links: vec![IndexLinkValue {
                                name: link.clone(),
                                targets: vec![LinkedEntityKey {
                                    schema: stock.clone(),
                                    entity_id: variant,
                                    locale: None,
                                }],
                            }],
                        },
                    },
                )?,
            )
            .await?;
    }

    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    crate::inventory_index::register_inventory_stock_query_admission(&mut admissions)?;
    admissions.require_current_link_targets("product", root.clone())?;
    let query = IndexQuery {
        scope: IndexQueryScope {
            tenant_id: TENANT,
            locale: None,
        },
        schema: root,
        fields: vec![FieldPath::new(id)],
        filter: Some(stock_at_least(link.clone(), 0)?),
        order_by: vec![OrderExpr {
            field: FieldPath::linked([link], FieldName::new("available")?),
            direction: OrderDirection::MinAsc,
        }],
        pagination: Pagination::Cursor {
            first: 1,
            after: None,
        },
        include_exact_count: true,
    };
    Ok((
        PostgresIndexQueryPort::with_admissions(db.clone(), Arc::new(schemas), admissions),
        query,
    ))
}

fn stock_at_least(link: LinkName, threshold: i64) -> TestResult<FilterExpr> {
    Ok(FilterExpr::AnyLinked {
        link: link.clone(),
        predicate: Box::new(FilterExpr::Gte(
            FieldPath::linked([link], FieldName::new("available")?),
            IndexValue::Integer(threshold),
        )),
    })
}

async fn assert_product_pages(
    port: &PostgresIndexQueryPort,
    initial: &IndexQuery,
    expected: &[(Uuid, i64)],
) -> TestResult<()> {
    let mut query = initial.clone();
    if expected.is_empty() {
        let page = port.execute_query(query).await?;
        assert!(page.items.is_empty() && !page.has_more && page.next_cursor.is_none());
        assert_eq!(page.exact_count, Some(0));
        return Ok(());
    }
    for (position, (product, amount)) in expected.iter().enumerate() {
        let page = port.execute_query(query.clone()).await?;
        assert_eq!(page.exact_count, Some(expected.len() as u64));
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.entity_id)
                .collect::<Vec<_>>(),
            [*product]
        );
        assert_eq!(page.has_more, position + 1 < expected.len());
        if page.has_more {
            let cursor = page.next_cursor.ok_or("missing stock continuation")?;
            assert_eq!(
                CursorCodec::decode_scoped_for_query(&cursor, &query, port.registry())?
                    .order_values,
                [IndexValue::Integer(*amount)]
            );
            query.pagination = Pagination::Cursor {
                first: 1,
                after: Some(cursor),
            };
        } else {
            assert!(page.next_cursor.is_none());
        }
    }
    Ok(())
}
