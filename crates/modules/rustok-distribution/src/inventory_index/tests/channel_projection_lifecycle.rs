use crate::inventory_index::{
    ChannelStockEventScopes, ChannelStockRefresh, ChannelStockRefreshError, VerifiedChannelStock,
    channel_stock_entity_id, channel_stock_index_schema, configure_channel_stock_events,
    publish_channel_stock_to_separate_store, read_verified_channel_stock_from_separate_store,
    refresh_channel_stock_index, register_channel_stock_query_admission,
};
use rustok_index::MutationApplyOutcome;
use rustok_inventory::source_history::{
    InventoryChannelBackfill, InventoryChannelBackfillKey, InventoryChannelBackfillState,
};
use rustok_runtime::{HostRuntimeContext, ModuleWorkRegistrations, ModuleWorkScheduler};
use rustok_test_utils::{
    create_postgres_database, drop_postgres_database_if_exists, postgres_database_url,
    unique_postgres_database_name,
};

use crate::inventory_index::backfill_worker::{BackfillRegistration, BackfillTarget};

use super::*;

pub(super) async fn exercise(
    fixture: &Fixture,
    history: &InventorySourceHistory,
    owner: &PortContext,
    events: &TransactionalEventBus,
    location: Uuid,
    available: i64,
) -> TestResult<()> {
    let db = &fixture.db;
    let manager = SchemaManager::new(db);
    let migration = rustok_channel::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20260325_000001_create_channels")
        .ok_or("missing Channel storage migration")?;
    migration.up(&manager).await?;
    let alpha = Uuid::from_u128(61);
    let beta = Uuid::from_u128(62);
    let destination = Uuid::from_u128(63);
    let gamma = Uuid::from_u128(64);
    let backfill = Uuid::from_u128(65);
    db.execute_unprepared(&format!(
        "INSERT INTO channels (id, tenant_id, slug, name) VALUES
             ('{alpha}', '{TENANT}', 'alpha', 'Alpha'), ('{beta}', '{TENANT}', 'beta', 'Beta'),
             ('{gamma}', '{TENANT}', 'gamma', 'Gamma');
         INSERT INTO index_storage_identity (singleton, storage_id) VALUES (true, '{destination}')"
    ))
    .await?;
    let request = |channel_id, slug: &'static str| ChannelStockRefresh {
        context: owner.clone().with_channel(slug),
        channel_id,
        baseline_id: BASELINE,
        variants: vec![VARIANT, SECOND],
        index_storage_id: destination,
    };
    let schema = channel_stock_index_schema()?;
    let mut schemas = SchemaRegistry::new();
    schemas.register_batch([schema.clone()])?;
    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    register_channel_stock_query_admission(&mut admissions)?;
    let schemas = Arc::new(schemas);
    let raw = PostgresIndexQueryPort::new(db.clone(), Arc::clone(&schemas));
    let admitted = PostgresIndexQueryPort::with_admissions(db.clone(), schemas, admissions);

    let mut wrong_destination = request(alpha, "alpha");
    wrong_destination.index_storage_id = Uuid::from_u128(64);
    assert!(matches!(
        refresh_channel_stock_index(db, wrong_destination).await,
        Err(ChannelStockRefreshError::Index)
    ));
    let first = refresh_channel_stock_index(db, request(alpha, "alpha")).await?;
    assert_eq!(first.len(), 2); // one live zero, one retained deletion
    assert!(
        first
            .iter()
            .all(|outcome| matches!(outcome, MutationApplyOutcome::Applied { .. }))
    );
    let duplicate = refresh_channel_stock_index(db, request(alpha, "alpha")).await?;
    assert!(
        duplicate
            .iter()
            .all(|outcome| matches!(outcome, MutationApplyOutcome::Duplicate { .. }))
    );
    let configured = serde_json::json!([{
        "tenant_id": TENANT, "index_storage_id": destination,
        "channels": [
            {"id": beta, "slug": "beta"},
            {"id": alpha, "slug": "alpha"},
            {"id": gamma, "slug": "gamma", "backfill_id": backfill}
        ]
    }]);
    let mut extensions = fixture.extensions();
    configure_channel_stock_events(&mut extensions, db, "[]")?;
    assert!(!extensions.contains::<ChannelStockEventScopes>());
    let mut duplicate_config = configured.clone();
    duplicate_config
        .as_array_mut()
        .ok_or("expected config array")?
        .push(configured[0].clone());
    assert!(
        configure_channel_stock_events(&mut extensions, db, &duplicate_config.to_string()).is_err()
    );
    assert!(!extensions.contains::<ChannelStockEventScopes>());
    configure_channel_stock_events(&mut extensions, db, &configured.to_string())?;
    let scopes = extensions
        .get::<ChannelStockEventScopes>()
        .ok_or("missing selected scopes")?;
    let beta_context = owner.clone().with_channel("beta");
    let alpha_context = owner.clone().with_channel("alpha");
    let receipts = fixture.inbox_count().await;
    let first = scopes
        .backfill_page(db, &beta_context, BASELINE, beta, None, 1)
        .await?;
    assert_eq!(first.scanned, 1);
    let cursor = first.next.ok_or("missing next channel page")?;
    assert_eq!(fixture.inbox_count().await, receipts + 1);
    assert!(matches!(
        scopes
            .backfill_page(db, &alpha_context, BASELINE, alpha, Some(&cursor), 1)
            .await,
        Err(ChannelStockRefreshError::Invalid)
    ));
    assert!(matches!(
        scopes
            .backfill_page(
                db,
                &beta_context,
                Uuid::from_u128(8),
                beta,
                Some(&cursor),
                1
            )
            .await,
        Err(ChannelStockRefreshError::Invalid)
    ));
    let resumed = serde_json::from_str(&serde_json::to_string(&cursor)?)?;
    let mut wrong_scopes = ChannelStockEventScopes::default();
    wrong_scopes.register(TENANT, Uuid::from_u128(66), vec![(beta, "beta".into())])?;
    assert!(matches!(
        wrong_scopes
            .backfill_page(db, &beta_context, BASELINE, beta, None, 1)
            .await,
        Err(ChannelStockRefreshError::Index)
    ));
    assert!(matches!(
        wrong_scopes
            .backfill_page(db, &beta_context, BASELINE, beta, Some(&resumed), 1)
            .await,
        Err(ChannelStockRefreshError::Invalid)
    ));
    let last = scopes
        .backfill_page(db, &beta_context, BASELINE, beta, Some(&resumed), 1)
        .await?;
    assert_eq!(last.scanned, 1);
    assert!(last.next.is_none());
    assert_eq!(fixture.inbox_count().await, receipts + 2); // live row plus retained deletion
    let retry = scopes
        .backfill_page(db, &beta_context, BASELINE, beta, Some(&cursor), 1)
        .await?;
    assert!(retry.next.is_none());
    assert_eq!(fixture.inbox_count().await, receipts + 2);
    assert_channel(&admitted, alpha, "alpha", Some(0)).await?;
    assert_channel(&admitted, beta, "beta", Some(available)).await?;

    let automatic_host = extensions.apply_to_host_runtime(HostRuntimeContext::new(db.clone()));
    let registration = BackfillRegistration(vec![BackfillTarget {
        tenant_id: TENANT,
        key: InventoryChannelBackfillKey {
            index_storage_id: destination,
            channel_id: gamma,
            channel_slug: "gamma".into(),
            backfill_id: backfill,
        },
    }]);
    let progress = || async {
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                format!(
                    "SELECT after_variant_id, completed FROM inventory_channel_stock_backfills
                     WHERE tenant_id = '{TENANT}' AND backfill_id = '{backfill}'"
                ),
            ))
            .await?;
        row.map(|row| {
            Ok::<_, sea_orm::DbErr>((
                row.try_get::<Option<Uuid>>("", "after_variant_id")?,
                row.try_get::<bool>("", "completed")?,
            ))
        })
        .transpose()
    };
    let before = fixture.inbox_count().await;
    let worker = ModuleWorkScheduler::new();
    registration
        .register_pages(&automatic_host, &worker, 1)
        .await?;
    let selected_schema = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_schema() AS name",
        ))
        .await?
        .ok_or("missing stand schema")?
        .try_get::<String>("", "name")?;
    let mut options = ConnectOptions::new(std::env::var("RUSTOK_INVENTORY_INDEX_DATABASE_URL")?);
    options.max_connections(1);
    let other = Database::connect(options).await?;
    // The schema is a fixture-generated name from this connection, not external input.
    other
        .execute_unprepared(&format!("SET search_path TO \"{selected_schema}\""))
        .await?;
    let overlapping = other.begin().await?;
    overlapping
        .execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .await?;
    assert!(matches!(
        InventoryChannelBackfill::begin(
            &overlapping,
            &owner.clone().with_channel("gamma"),
            BASELINE,
            &registration.0[0].key,
        )
        .await?,
        InventoryChannelBackfillState::Ready(_)
    ));
    assert_eq!(worker.run_once().await?, 1);
    assert_eq!(progress().await?, None);
    assert_eq!(fixture.inbox_count().await, before);
    overlapping.rollback().await?;
    db.execute_unprepared(
        "ALTER TABLE inventory_channel_stock_backfills
        ADD CONSTRAINT fixture_deny_backfill_cursor CHECK (false)",
    )
    .await?;
    assert_eq!(worker.run_once().await?, 1);
    assert_eq!(progress().await?, None);
    assert_eq!(fixture.inbox_count().await, before);
    assert_channel(&raw, gamma, "gamma", None).await?;
    db.execute_unprepared(
        "ALTER TABLE inventory_channel_stock_backfills
        DROP CONSTRAINT fixture_deny_backfill_cursor",
    )
    .await?;
    assert_eq!(worker.run_once().await?, 1);
    assert_eq!(progress().await?, Some((Some(VARIANT), false)));
    assert_eq!(fixture.inbox_count().await, before + 1);
    assert_channel(&admitted, gamma, "gamma", Some(0)).await?;
    drop(worker);

    // Fresh registrations and scheduler have no shared in-memory position.
    let worker = ModuleWorkScheduler::new();
    automatic_host
        .shared_get::<ModuleWorkRegistrations>()
        .ok_or("missing configured ModuleWork")?
        .register_all(&automatic_host, &worker)
        .await?;
    fixture.authority.revoked.store(true, Ordering::SeqCst);
    assert_eq!(worker.run_once().await?, 1);
    assert_eq!(progress().await?, Some((Some(VARIANT), false)));
    assert_eq!(fixture.inbox_count().await, before + 1);
    fixture.authority.revoked.store(false, Ordering::SeqCst);
    assert_eq!(worker.run_once().await?, 1);
    assert_eq!(progress().await?, Some((None, true)));
    assert_eq!(fixture.inbox_count().await, before + 2);
    assert_eq!(worker.run_once().await?, 1);
    assert_eq!(fixture.inbox_count().await, before + 2);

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
    // Activating the global baseline again must not silently claim scoped backfill.
    handler
        .handle_contract(&saved_envelope(db, BASELINE).await?)
        .await?;

    let updated = history
        .set_location_channel_visibility(
            owner,
            events,
            StockLocationChannelVisibilityChange {
                location_id: location,
                expected_channels: vec!["beta".to_owned()],
                allowed_channels: vec!["alpha".to_owned()],
            },
        )
        .await?;
    assert_eq!(updated.invalidated_variants, 1); // deleted SKU is not re-enrolled
    assert_channel(&raw, alpha, "alpha", Some(0)).await?;
    assert_channel(&raw, beta, "beta", Some(available)).await?;
    assert_channel(&admitted, alpha, "alpha", None).await?;
    assert_channel(&admitted, beta, "beta", None).await?;
    let current = history.load(owner, BASELINE, &[VARIANT]).await?.remove(0);
    let envelope = saved_envelope(db, current.change_id).await?;
    let blocked_id = channel_stock_entity_id(VARIANT, beta, "beta");
    // Alpha writes first. Reject the new Beta revision after Alpha's write
    // to prove that neither scope commits and the handler withholds success.
    db.execute_unprepared(&format!(
        "ALTER TABLE index_entities ADD CONSTRAINT fixture_block_beta_refresh
         CHECK (entity_id <> '{blocked_id}' OR source_version < {})",
        current.source_version,
    ))
    .await?;
    let error = handler
        .handle_contract(&envelope)
        .await
        .expect_err("Beta write must withhold ACK");
    assert!(
        error
            .to_string()
            .contains("inventory.index_channel_refresh_unavailable")
    );
    assert_channel(&raw, alpha, "alpha", Some(0)).await?;
    assert_channel(&raw, beta, "beta", Some(available)).await?;
    assert_channel(&admitted, alpha, "alpha", None).await?;
    db.execute_unprepared("ALTER TABLE index_entities DROP CONSTRAINT fixture_block_beta_refresh")
        .await?;
    handler.handle_contract(&envelope).await?;
    let receipts = fixture.inbox_count().await;
    handler.handle_contract(&envelope).await?;
    assert_eq!(fixture.inbox_count().await, receipts);
    assert_channel(&admitted, alpha, "alpha", Some(available)).await?;
    assert_channel(&admitted, beta, "beta", Some(0)).await?;

    // Channel changes do not need to create a fake stock revision to make
    // an inactive scope inadmissible.
    db.execute_unprepared(&format!(
        "UPDATE channels SET is_active = false WHERE id = '{beta}'"
    ))
    .await?;
    assert!(matches!(
        refresh_channel_stock_index(db, request(beta, "beta")).await,
        Err(ChannelStockRefreshError::ChannelNotCurrent)
    ));
    assert!(matches!(
        scopes
            .backfill_page(db, &beta_context, BASELINE, beta, Some(&cursor), 1)
            .await,
        Err(ChannelStockRefreshError::ChannelNotCurrent)
    ));
    assert_channel(&admitted, beta, "beta", None).await?;
    assert_channel(&admitted, alpha, "alpha", Some(available)).await?;
    history
        .set_location_channel_visibility(
            owner,
            events,
            StockLocationChannelVisibilityChange {
                location_id: location,
                expected_channels: vec!["alpha".into()],
                allowed_channels: vec!["beta".into()],
            },
        )
        .await?;
    // An older authentic delivery observes the newer owner revision instead of
    // replaying old quantities; the eventual current event is then a duplicate.
    handler.handle_contract(&envelope).await?;
    let latest = history.load(owner, BASELINE, &[VARIANT]).await?.remove(0);
    let receipts = fixture.inbox_count().await;
    handler
        .handle_contract(&saved_envelope(db, latest.change_id).await?)
        .await?;
    assert_eq!(fixture.inbox_count().await, receipts);
    assert_channel(&admitted, alpha, "alpha", Some(0)).await?;
    let saved_beta = db.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        format!("SELECT source_version::bigint AS revision FROM index_entities WHERE entity_id = '{blocked_id}'"),
    )).await?.ok_or("missing previous Beta row")?;
    assert_eq!(
        saved_beta.try_get::<i64>("", "revision")?,
        current.source_version as i64
    );
    assert_channel(&raw, beta, "beta", Some(0)).await?;
    assert_channel(&admitted, beta, "beta", None).await?;
    separate_destination(
        fixture,
        history,
        owner,
        events,
        location,
        &request(alpha, "alpha"),
        available,
    )
    .await
}

async fn separate_destination(
    fixture: &Fixture,
    history: &InventorySourceHistory,
    owner: &PortContext,
    events: &TransactionalEventBus,
    location: Uuid,
    request: &ChannelStockRefresh,
    available: i64,
) -> TestResult<()> {
    let url = std::env::var("RUSTOK_INVENTORY_INDEX_DATABASE_URL")?;
    let control = Database::connect(url.as_str()).await?;
    let name = unique_postgres_database_name("m8_stock_index");
    create_postgres_database(&control, &name).await?;
    let outcome = async {
        let target = Database::connect(postgres_database_url(&url, &name)).await?;
        let outcome = exercise_separate_target(
            fixture,
            &target,
            (history, owner, events),
            location,
            request,
            available,
        )
        .await;
        target.close().await?;
        outcome
    }
    .await;
    let cleanup = drop_postgres_database_if_exists(&control, &name).await;
    outcome?;
    cleanup?;
    Ok(())
}

async fn exercise_separate_target(
    fixture: &Fixture,
    target: &DatabaseConnection,
    (history, owner, events): (
        &InventorySourceHistory,
        &PortContext,
        &TransactionalEventBus,
    ),
    location: Uuid,
    request: &ChannelStockRefresh,
    available: i64,
) -> TestResult<()> {
    let db = &fixture.db;
    let tenant = TENANT;
    let owner_receipts = fixture.inbox_count().await;
    let destination = Uuid::from_u128(70);
    let mut request = request.clone();
    request.index_storage_id = destination;
    let alpha = request.channel_id;
    target
        .execute_unprepared(&format!(
            "CREATE TABLE tenants (id UUID PRIMARY KEY); INSERT INTO tenants VALUES ('{tenant}')"
        ))
        .await?;
    let manager = SchemaManager::new(target);
    for migration in IndexModule.migrations() {
        migration.up(&manager).await?;
    }
    for table in [
        "inventory_source_records",
        "inventory_levels",
        "channels",
        "products",
    ] {
        assert!(
            !manager.has_table(table).await?,
            "Index contains owner table {table}"
        );
    }
    target.execute_unprepared(&format!(
        "INSERT INTO index_storage_identity (singleton, storage_id) VALUES (true, '{destination}')"
    )).await?;
    let publish =
        async |request| publish_channel_stock_to_separate_store(db, target, request).await;
    let read =
        async |request| read_verified_channel_stock_from_separate_store(db, target, request).await;
    assert!(matches!(
        read(request.clone()).await,
        Err(ChannelStockRefreshError::IndexNotCurrent)
    ));
    let mut unauthorized = request.clone();
    unauthorized.context.claims.clear();
    unauthorized.channel_id = Uuid::new_v4();
    assert!(matches!(
        publish(unauthorized).await,
        Err(ChannelStockRefreshError::Inventory(
            InventorySourceError::Forbidden
        ))
    ));
    let mut wrong_destination = request.clone();
    wrong_destination.index_storage_id = Uuid::from_u128(71);
    assert!(matches!(
        publish(wrong_destination).await,
        Err(ChannelStockRefreshError::Index)
    ));

    let mut wrong_read_target = request.clone();
    wrong_read_target.index_storage_id = Uuid::from_u128(71);
    assert!(matches!(
        read(wrong_read_target).await,
        Err(ChannelStockRefreshError::Index)
    ));
    let mut unauthorized_read = request.clone();
    unauthorized_read.context.claims.clear();
    assert!(matches!(
        read(unauthorized_read).await,
        Err(ChannelStockRefreshError::Inventory(
            InventorySourceError::Forbidden
        ))
    ));
    let mut wrong_read_channel = request.clone();
    wrong_read_channel.context = wrong_read_channel.context.with_channel("beta");
    assert!(matches!(
        read(wrong_read_channel).await,
        Err(ChannelStockRefreshError::ChannelNotCurrent)
    ));
    let mut untracked = request.clone();
    untracked.variants.push(Uuid::new_v4());
    assert!(matches!(
        read(untracked).await,
        Err(ChannelStockRefreshError::Inventory(
            InventorySourceError::StateUnverified
        ))
    ));

    // Refuse the second sorted key after the first key was written. Neither
    // the first snapshot nor its receipt may survive the destination rollback.
    let blocked = channel_stock_entity_id(VARIANT, alpha, "alpha")
        .max(channel_stock_entity_id(SECOND, alpha, "alpha"));
    target.execute_unprepared(&format!(
        "ALTER TABLE index_entities ADD CONSTRAINT fixture_refuse_remote_stock CHECK (entity_id <> '{blocked}')"
    )).await?;
    assert!(matches!(
        publish(request.clone()).await,
        Err(ChannelStockRefreshError::Index)
    ));
    for table in ["index_entities", "index_inbox"] {
        let count = target
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                format!("SELECT count(*) AS count FROM {table}"),
            ))
            .await?
            .ok_or("missing rollback count")?
            .try_get::<i64>("", "count")?;
        assert_eq!(count, 0, "destination rollback left partial {table}");
    }
    target
        .execute_unprepared(
            "ALTER TABLE index_entities DROP CONSTRAINT fixture_refuse_remote_stock",
        )
        .await?;
    let outcomes = publish(request.clone()).await?;
    assert_eq!(outcomes.len(), 2);
    assert!(
        outcomes
            .iter()
            .all(|outcome| matches!(outcome, MutationApplyOutcome::Applied { .. }))
    );
    let retry = publish(request.clone()).await?;
    assert_eq!(retry.len(), 2);
    assert!(
        retry
            .iter()
            .all(|outcome| matches!(outcome, MutationApplyOutcome::Duplicate { .. }))
    );
    let schema = channel_stock_index_schema()?;
    let mut registry = SchemaRegistry::new();
    registry.register_batch([schema.clone()])?;
    let port = PostgresIndexQueryPort::new(target.clone(), Arc::new(registry));
    assert_channel(&port, alpha, "alpha", Some(0)).await?;
    let verified = |available| {
        [
            VerifiedChannelStock {
                variant_id: VARIANT,
                product_id: PRODUCT_A,
                available: Some(available),
            },
            VerifiedChannelStock {
                variant_id: SECOND,
                product_id: PRODUCT_B,
                available: None,
            },
        ]
    };
    assert_eq!(read(request.clone()).await?, verified(0));
    let live = channel_stock_entity_id(VARIANT, alpha, "alpha");
    for quantity in [99, 0] {
        target.execute_unprepared(&format!(
            "UPDATE index_entities SET payload = jsonb_set(payload, '{{available,value}}', '{quantity}')
             WHERE entity_id = '{live}'"
        )).await?;
        if quantity != 0 {
            assert!(matches!(
                read(request.clone()).await,
                Err(ChannelStockRefreshError::IndexNotCurrent)
            ));
            // Verification never repairs a mismatched payload or replaces its receipt.
            assert_channel(&port, alpha, "alpha", Some(quantity)).await?;
        }
    }
    let deleted = channel_stock_entity_id(SECOND, alpha, "alpha");
    assert!(target.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        format!("SELECT 1 FROM index_entities WHERE entity_id = '{deleted}' AND is_deleted AND payload IS NULL"),
    )).await?.is_some());

    history
        .set_location_channel_visibility(
            owner,
            events,
            StockLocationChannelVisibilityChange {
                location_id: location,
                expected_channels: vec!["beta".into()],
                allowed_channels: vec!["alpha".into()],
            },
        )
        .await?;
    assert_channel(&port, alpha, "alpha", Some(0)).await?;
    assert!(
        matches!(
            read(request.clone()).await,
            Err(ChannelStockRefreshError::IndexNotCurrent)
        ),
        "unchanged physical stock still needs a new channel projection after routing changes"
    );
    let refreshed = publish(request.clone()).await?;
    assert!(
        refreshed
            .iter()
            .any(|outcome| matches!(outcome, MutationApplyOutcome::Applied { .. }))
    );
    assert_channel(&port, alpha, "alpha", Some(available)).await?;
    assert_eq!(
        read(request.clone()).await?,
        verified(i32::try_from(available)?)
    );
    let outcome = publish(request.clone()).await?;
    assert!(
        outcome
            .iter()
            .all(|result| matches!(result, MutationApplyOutcome::Duplicate { .. }))
    );
    // Keep the correct rows but lose one tombstone receipt. The reader
    // must not return the still-current live SKU as a partial batch.
    target
        .execute_unprepared(&format!(
            "DELETE FROM index_inbox WHERE source_name = 'inventory-channel-stock'
          AND entity_id = '{deleted}'"
        ))
        .await?;
    assert_channel(&port, alpha, "alpha", Some(available)).await?;
    assert!(matches!(
        read(request).await,
        Err(ChannelStockRefreshError::IndexNotCurrent)
    ));
    #[allow(clippy::print_stdout)]
    {
        println!("M8 separate Index verifies current channel stock before returning a batch");
    }
    assert_eq!(
        fixture.inbox_count().await,
        owner_receipts,
        "remote publication wrote to the owner Index"
    );
    Ok(())
}

async fn assert_channel(
    port: &PostgresIndexQueryPort,
    channel: Uuid,
    slug: &str,
    available: Option<i64>,
) -> TestResult<()> {
    let field = |name| FieldName::new(name).map(FieldPath::new);
    let page = port
        .execute_query(IndexQuery {
            scope: IndexQueryScope {
                tenant_id: TENANT,
                locale: None,
            },
            schema: channel_stock_index_schema()?.reference,
            fields: vec![field("available")?],
            filter: Some(FilterExpr::And(vec![
                FilterExpr::Eq(field("channel_id")?, IndexValue::Uuid(channel)),
                FilterExpr::Eq(field("channel_slug")?, IndexValue::String(slug.to_owned())),
            ])),
            order_by: vec![],
            pagination: Pagination::Cursor {
                first: 2,
                after: None,
            },
            include_exact_count: true,
        })
        .await?;
    let expected = available.map(|amount| {
        (
            channel_stock_entity_id(VARIANT, channel, slug),
            IndexValue::Integer(amount),
        )
    });
    assert_eq!(page.exact_count, Some(u64::from(expected.is_some())));
    assert_eq!(
        page.items
            .into_iter()
            .map(|item| (item.entity_id, item.fields[0].value.clone()))
            .collect::<Vec<_>>(),
        expected.into_iter().collect::<Vec<_>>(),
    );
    Ok(())
}
