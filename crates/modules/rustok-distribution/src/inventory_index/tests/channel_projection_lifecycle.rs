use crate::inventory_index::{
    ChannelStockRefresh, ChannelStockRefreshError, channel_stock_entity_id,
    channel_stock_index_schema, refresh_channel_stock_index,
    register_channel_stock_query_admission,
};
use rustok_index::MutationApplyOutcome;

use super::*;

pub(super) async fn exercise(
    db: &DatabaseConnection,
    history: &InventorySourceHistory,
    owner: &PortContext,
    events: &TransactionalEventBus,
    location: Uuid,
    available: i64,
) -> TestResult<()> {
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
    refresh_channel_stock_index(db, request(beta, "beta")).await?;
    assert_channel(&admitted, alpha, "alpha", Some(0)).await?;
    assert_channel(&admitted, beta, "beta", Some(available)).await?;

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
    refresh_channel_stock_index(db, request(alpha, "alpha")).await?;
    assert_channel(&admitted, alpha, "alpha", Some(available)).await?;
    assert_channel(&admitted, beta, "beta", None).await?;
    refresh_channel_stock_index(db, request(beta, "beta")).await?;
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
    assert_channel(&admitted, beta, "beta", None).await?;
    assert_channel(&admitted, alpha, "alpha", Some(available)).await?;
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
