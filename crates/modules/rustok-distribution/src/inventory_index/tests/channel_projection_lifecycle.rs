use crate::inventory_index::{
    ChannelStockEventScopes, ChannelStockRefresh, ChannelStockRefreshError,
    channel_stock_entity_id, channel_stock_index_schema, configure_channel_stock_events,
    refresh_channel_stock_index, register_channel_stock_query_admission,
};
use rustok_index::MutationApplyOutcome;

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
    db.execute_unprepared(&format!(
        "INSERT INTO channels (id, tenant_id, slug, name) VALUES
             ('{alpha}', '{TENANT}', 'alpha', 'Alpha'), ('{beta}', '{TENANT}', 'beta', 'Beta');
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
        "channels": [{"id": beta, "slug": "beta"}, {"id": alpha, "slug": "alpha"}]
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
