use std::{collections::BTreeMap, sync::Arc, time::Duration};

use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext};
use rustok_core::events::{MemoryTransport, TransactionalEventBus};
use rustok_distribution::pricing_index::{
    BasePriceIndexLinkFenceError, apply_base_price_index_snapshot, base_price_index_entity_id,
    base_price_index_schema, base_price_link_index_schema, lock_base_price_index_link_plan,
    lock_delivered_base_price_index_link_plan, plan_base_price_index_links,
    prepare_base_price_index_link_plan, publish_base_price_index_links,
    register_base_price_link_query_admission, register_base_price_query_admission,
};
use rustok_index::{
    CursorCodec, FieldCardinality, IndexField, IndexLink, IndexLinkValue, IndexRecord, IndexSchema,
    IndexValueType, LinkCardinality, LinkedEntityKey, LocaleMode,
    PostgresIndexQueryAdmissionCatalog, PostgresIndexQueryPort, SchemaRegistry,
};
use rustok_pricing::{
    PricingService, STOREFRONT_CARD_PRICE_READ_CLAIM, StorefrontVariantBasePriceSnapshot,
};
use rustok_product::{
    CatalogService, FilteredPublishedProductsRequest, PRODUCT_VARIANT_REPLAY_READ_CLAIM,
    PostgresProductVariantReplay, ProductCatalogReadPort, ProductVariantReplayPort,
    ProductVariantReplayScan, ProductVariantReplayState, StorefrontProductListQuery,
};
use sea_orm::{DbErr, RuntimeErr, TransactionTrait};

use super::*;

#[cfg(feature = "mod-inventory")]
#[path = "channel_stock_order.rs"]
mod channel_stock_order;

#[cfg(feature = "mod-inventory")]
#[path = "federated_commerce.rs"]
mod federated_commerce;

#[cfg(all(feature = "mod-inventory", feature = "mod-marketplace_listing"))]
#[path = "commerce_load.rs"]
mod commerce_load;

const CHANNEL: &str = "alpha";
const CURRENCY: &str = "USD";

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL database"]
async fn current_price_orders_products_by_the_matching_variant_minimum() -> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let result = exercise(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

async fn exercise(database: &TestDatabase) -> TestResult<()> {
    seed_m8_variant_and_translation(&database.writer).await?;
    database
        .writer
        .execute_unprepared(&format!(
            "UPDATE products SET status = 'active', published_at = CURRENT_TIMESTAMP,
             metadata = '{{}}'::jsonb WHERE tenant_id = '{TENANT_ID}'"
        ))
        .await?;
    let manager = SchemaManager::new(&database.migration);
    for step in rustok_region::migrations::migrations()
        .into_iter()
        .chain(rustok_pricing::migrations::migrations())
    {
        step.up(&manager).await?;
    }
    let owner = embedded_pricing_service(
        database.source.clone(),
        TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
    )
    .with_channel_runtime(Some(
        rustok_distribution::in_process_pricing_channel_runtime(database.source.clone()),
    ));
    let context = PortContext::new(
        TENANT_ID.to_string(),
        PortActor::service("m8-current-price-order"),
        "en",
        "m8-current-price-order",
    )
    .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
    .with_channel(CHANNEL)
    .with_deadline(Duration::from_secs(10));
    let direct_catalog = CatalogService::new(
        database.source.clone(),
        TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
    );
    let direct_ids = || direct_product_ids(&direct_catalog, &context, None);
    let snapshot = || {
        owner.read_storefront_variant_base_price_snapshot(
            context.clone(),
            vec![PRODUCT_A_ID, PRODUCT_B_ID],
            CURRENCY.to_owned(),
        )
    };
    let unpriced = snapshot().await?;
    let baseline = plan_base_price_index_links(&unpriced)?;
    assert_eq!(baseline.variants().len(), 3);
    assert!(
        baseline
            .variants()
            .iter()
            .all(|row| row.price_revision == 1 && row.target.is_none())
    );
    let fence = database.work.begin().await?;
    assert!(matches!(
        lock_base_price_index_link_plan(&fence, &baseline).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));
    fence.rollback().await?;

    let destination = Uuid::from_u128(902);
    database
        .mutation
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO index_storage_identity (singleton, storage_id) VALUES (true, $1)",
            [destination.into()],
        ))
        .await?;
    use rustok_pricing::index_projection::{
        BasePriceBaselineError, provision_base_price_baselines,
    };
    let shadow = database.work.begin().await?;
    shadow
        .execute_unprepared(&format!(
            r#"CREATE TEMP TABLE pricing_base_price_revisions
           (LIKE "{}".pricing_base_price_revisions INCLUDING ALL)"#,
            database.schema_name,
        ))
        .await?;
    assert!(matches!(
        provision_base_price_baselines(
            &shadow,
            &unpriced,
            rustok_product::index_projection::POSTGRES_LIVE_VARIANT_IDENTITIES
        )
        .await,
        Err(BasePriceBaselineError::NotCurrent)
    ));
    shadow.rollback().await?;
    // Seed a matching row in a shadow table. Rejecting this query must
    // depend on Channel's native-schema witness, not on an empty shadow.
    let shadow = database.work.begin().await?;
    shadow
        .execute_unprepared(&format!(
            r#"CREATE TEMP TABLE channels AS
           SELECT * FROM "{}".channels WHERE id = '{}'"#,
            database.schema_name, CHANNEL_A_ID,
        ))
        .await?;
    assert!(matches!(
        provision_base_price_baselines(
            &shadow,
            &unpriced,
            rustok_product::index_projection::POSTGRES_LIVE_VARIANT_IDENTITIES
        )
        .await,
        Err(BasePriceBaselineError::NotCurrent)
    ));
    shadow.rollback().await?;

    let fence = database.work.begin().await?;
    assert_eq!(
        provision_base_price_baselines(
            &fence,
            &unpriced,
            rustok_product::index_projection::POSTGRES_LIVE_VARIANT_IDENTITIES
        )
        .await?,
        3
    );
    assert_eq!(
        provision_base_price_baselines(
            &fence,
            &unpriced,
            rustok_product::index_projection::POSTGRES_LIVE_VARIANT_IDENTITIES
        )
        .await?,
        0
    );
    assert_owner_write_blocked(
        database,
        &format!("SELECT id FROM channels WHERE id = '{CHANNEL_A_ID}' FOR UPDATE"),
    )
    .await?;
    let first_price = Uuid::from_u128(705);
    assert_owner_write_blocked(
        database,
        &format!(
            "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
         VALUES ('{first_price}', '{VARIANT_B_ID}', 'USD', 1525, 15.25)"
        ),
    )
    .await?;
    fence.rollback().await?;

    assert!(matches!(
        prepare_base_price_index_link_plan(&database.mutation, Uuid::from_u128(903), &unpriced)
            .await,
        Err(BasePriceIndexLinkFenceError::Destination(_))
    ));
    database
        .mutation
        .execute_unprepared(
            "ALTER TABLE index_entities ADD CONSTRAINT fixture_block_price
         CHECK (module_name <> 'rustok-pricing')",
        )
        .await?;
    assert!(matches!(
        prepare_base_price_index_link_plan(&database.mutation, destination, &unpriced).await,
        Err(BasePriceIndexLinkFenceError::Preparation(_))
    ));
    let witness = database.work.begin().await?;
    assert!(
        matches!(
            lock_base_price_index_link_plan(&witness, &baseline).await,
            Err(BasePriceIndexLinkFenceError::NotCurrent)
        ),
        "Index write failure must also roll back baseline creation"
    );
    witness.rollback().await?;
    let effects = database
        .work
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT (SELECT count(*) FROM index_entities) + (SELECT count(*) FROM index_inbox)
              + (SELECT count(*) FROM index_schemas) AS written",
        ))
        .await?
        .ok_or("missing price preparation side effects")?;
    assert_eq!(effects.try_get::<i64>("", "written")?, 0);
    database
        .mutation
        .execute_unprepared("ALTER TABLE index_entities DROP CONSTRAINT fixture_block_price")
        .await?;
    assert!(matches!(
        publish_base_price_index_links(&database.mutation, destination, &unpriced).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));
    for _ in 0..2 {
        assert_eq!(
            prepare_base_price_index_link_plan(&database.mutation, destination, &unpriced).await?,
            baseline
        );
    }
    let witness = database.work.begin().await?;
    assert_eq!(
        lock_delivered_base_price_index_link_plan(&witness, destination, &unpriced).await?,
        baseline
    );
    witness.rollback().await?;

    let outcomes =
        publish_base_price_index_links(&database.mutation, destination, &unpriced).await?;
    assert_eq!(
        outcomes,
        vec![MutationApplyOutcome::Applied { source_version: 1 }; 3]
    );
    assert_scope_edges(database, 3, 0).await?;
    let (link_port, link_query) = scoped_price_link_read(database)?;
    let no_prices = [
        (VARIANT_A_ID, None),
        (VARIANT_B_ID, None),
        (EXTRA_VARIANT_ID, None),
    ];
    assert_link_amounts(&link_port, &link_query, &no_prices).await?;
    let repeated =
        publish_base_price_index_links(&database.mutation, destination, &unpriced).await?;
    assert_eq!(
        repeated,
        vec![MutationApplyOutcome::Duplicate { source_version: 1 }; 3]
    );
    let price_a = Uuid::from_u128(702);
    database.writer.execute_unprepared(&format!(
        r#"
        UPDATE products SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["alpha"]}}}}'
        WHERE tenant_id = '{TENANT_ID}' AND id = '{PRODUCT_B_ID}';
        INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal, channel_id, channel_slug) VALUES
            ('{}', '{VARIANT_A_ID}', 'USD', 2000, 20.00, NULL, NULL),
            ('{price_a}', '{VARIANT_A_ID}', 'USD', 2250, 22.50, '{CHANNEL_A_ID}', 'alpha'),
            ('{}', '{VARIANT_A_ID}', 'USD', 2, 0.02, '{CHANNEL_B_ID}', 'beta'),
            ('{}', '{VARIANT_A_ID}', 'EUR', 1, 0.01, NULL, NULL),
            ('{}', '{VARIANT_B_ID}', 'USD', 1525, 15.25, NULL, NULL),
            ('{}', '{EXTRA_VARIANT_ID}', 'USD', 100, 1.00, NULL, NULL);
        "#,
        Uuid::from_u128(701), Uuid::from_u128(703), Uuid::from_u128(704),
        Uuid::from_u128(705), Uuid::from_u128(706),
    )).await?;

    let frozen = snapshot().await?;
    assert_link_amounts(&link_port, &link_query, &[]).await?;
    assert!(matches!(
        prepare_base_price_index_link_plan(&database.mutation, destination, &unpriced).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));
    assert_eq!(frozen.items().len(), 3);
    assert!(frozen.items().iter().all(|row| row.base_price_revision > 1));
    let witness = database.work.begin().await?;
    assert_eq!(
        provision_base_price_baselines(
            &witness,
            &unpriced,
            rustok_product::index_projection::POSTGRES_LIVE_VARIANT_IDENTITIES
        )
        .await?,
        0
    );
    assert!(matches!(
        lock_delivered_base_price_index_link_plan(&witness, destination, &unpriced).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));
    witness.rollback().await?;

    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    let price_schema = base_price_index_schema()?;
    register_base_price_query_admission(&mut admissions)?;
    let product_schema = comparison_schema("product")?;
    let variant_schema = comparison_schema("variant")?;
    admissions.require_current_link_targets("product", product_schema.clone())?;
    let variants = LinkName::new("variants")?;
    let prices = LinkName::new("prices")?;
    let id = FieldName::new("id")?;

    // Only the graph edges are disposable. Price rows and their freshness rule
    // are the real adapter's; no serving graph or source registry is changed.
    let linked_schema = |reference, name, target_schema, target_field| IndexSchema {
        reference,
        locale_mode: LocaleMode::None,
        fields: vec![IndexField {
            name: id.clone(),
            value_type: IndexValueType::Uuid,
            nullable: false,
            cardinality: FieldCardinality::One,
            selectable: true,
            filterable: true,
            sortable: false,
        }],
        links: vec![IndexLink {
            name,
            source_fields: vec![id.clone()],
            target_schema,
            target_fields: vec![target_field],
            cardinality: LinkCardinality::Many,
        }],
    };
    let graph = [
        linked_schema(
            product_schema.clone(),
            variants.clone(),
            variant_schema.clone(),
            id.clone(),
        ),
        linked_schema(
            variant_schema.clone(),
            prices.clone(),
            price_schema.reference.clone(),
            FieldName::new("variant_id")?,
        ),
    ];
    let mut registry = SchemaRegistry::new();
    registry.register_batch([graph[0].clone(), graph[1].clone(), price_schema.clone()])?;
    let registry = Arc::new(registry);
    let registrations = PostgresSchemaRegistrationStore::new(database.mutation.clone());
    for schema in &graph {
        registrations.register(TENANT_ID, schema).await?;
    }
    let witness = database.work.begin().await?;
    assert!(matches!(
        lock_delivered_base_price_index_link_plan(&witness, destination, &frozen).await,
        Err(BasePriceIndexLinkFenceError::NotDelivered)
    ));
    witness.rollback().await?;
    assert!(matches!(
        publish_base_price_index_links(&database.mutation, destination, &frozen).await,
        Err(BasePriceIndexLinkFenceError::NotDelivered)
    ));
    assert_scope_edges(database, 3, 0).await?;
    apply_base_price_index_snapshot(&database.mutation, &frozen).await?;
    assert_link_amounts(&link_port, &link_query, &[]).await?;
    publish_base_price_index_links(&database.mutation, destination, &frozen).await?;
    assert_scope_edges(database, 3, 3).await?;
    assert_link_amounts(
        &link_port,
        &link_query,
        &[
            (VARIANT_A_ID, Some(Decimal::new(2250, 2))),
            (VARIANT_B_ID, Some(Decimal::new(1525, 2))),
            (EXTRA_VARIANT_ID, Some(Decimal::ONE)),
        ],
    )
    .await?;
    assert!(matches!(
        publish_base_price_index_links(&database.mutation, destination, &unpriced).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));
    assert_scope_edges(database, 3, 3).await?;

    let mutation_store = PostgresMutationStore::new(database.mutation.clone());
    let record = |schema: &SchemaRef, entity_id, name: LinkName, targets| IndexRecord {
        key: EntityKey {
            tenant_id: TENANT_ID,
            schema: schema.clone(),
            entity_id,
            locale: None,
        },
        source_version: 1,
        fields: BTreeMap::from([(id.clone(), IndexValue::Uuid(entity_id))]),
        links: vec![IndexLinkValue { name, targets }],
    };
    let plan = plan_base_price_index_links(&frozen)?;
    assert_eq!(
        (
            plan.tenant_id(),
            plan.channel_id(),
            plan.channel_slug(),
            plan.currency_code()
        ),
        (TENANT_ID, CHANNEL_A_ID, CHANNEL, CURRENCY)
    );
    let fence = database.work.begin().await?;
    lock_base_price_index_link_plan(&fence, &plan).await?;
    for statement in [
        format!("UPDATE prices SET amount = 1250, amount_decimal = 12.50 WHERE id = '{price_a}'"),
        format!("UPDATE channels SET slug = 'renamed-alpha' WHERE id = '{CHANNEL_A_ID}'"),
        format!("UPDATE product_variants SET sku = 'updated-sku' WHERE id = '{VARIANT_A_ID}'"),
        format!("UPDATE products SET metadata = '{{}}'::jsonb WHERE id = '{PRODUCT_A_ID}'"),
    ] {
        assert_owner_write_blocked(database, &statement).await?;
    }
    fence.rollback().await?;
    let other_currency = owner
        .read_storefront_variant_base_price_snapshot(
            context.clone(),
            vec![PRODUCT_A_ID, PRODUCT_B_ID],
            "EUR".to_owned(),
        )
        .await?;
    let other_plan = plan_base_price_index_links(&other_currency)?;
    assert_eq!(other_plan.currency_code(), "EUR");
    let usd_a = plan
        .variants()
        .iter()
        .find(|row| row.variant_id == VARIANT_A_ID)
        .ok_or("missing USD SKU")?;
    let eur_a = other_plan
        .variants()
        .iter()
        .find(|row| row.variant_id == VARIANT_A_ID)
        .ok_or("missing EUR SKU")?;
    assert!(usd_a.target.is_some() && eur_a.target.is_some());
    assert_ne!(usd_a.target, eur_a.target);
    assert_eq!(usd_a.price_revision, eur_a.price_revision);
    let witness = database.work.begin().await?;
    assert!(matches!(
        lock_delivered_base_price_index_link_plan(&witness, Uuid::from_u128(903), &frozen).await,
        Err(BasePriceIndexLinkFenceError::Destination(_))
    ));
    witness.rollback().await?;
    let witness = database.work.begin().await?;
    assert!(matches!(
        lock_delivered_base_price_index_link_plan(&witness, destination, &other_currency).await,
        Err(BasePriceIndexLinkFenceError::NotDelivered)
    ));
    witness.rollback().await?;
    let witness = database.work.begin().await?;
    assert_eq!(
        lock_delivered_base_price_index_link_plan(&witness, destination, &frozen).await?,
        plan
    );
    witness.rollback().await?;

    // Identical-looking owner rows from another schema cannot authorize even
    // an exact receipt and a current Price in the intended Index destination.
    for relation in [
        "pricing_base_price_revisions",
        "product_variants",
        "products",
        "channels",
    ] {
        let witness = database.work.begin().await?;
        witness
            .execute_unprepared(&format!(
                r#"CREATE TEMP TABLE {relation} AS TABLE "{}".{relation}"#,
                database.schema_name,
            ))
            .await?;
        assert!(
            matches!(
                lock_delivered_base_price_index_link_plan(&witness, destination, &frozen).await,
                Err(BasePriceIndexLinkFenceError::NotCurrent)
            ),
            "shadowed owner relation: {relation}"
        );
        witness.rollback().await?;
    }

    // A persistent receipt cannot substitute for a missing or superseded entity.
    let price_key = usd_a.target.as_ref().ok_or("missing USD target")?.entity_id;
    for sql in [
        format!(
            "DELETE FROM index_entities WHERE entity_name = 'variant-base-price' AND entity_id = '{price_key}'"
        ),
        format!(
            "UPDATE index_entities SET source_version = source_version + 1 WHERE entity_name = 'variant-base-price' AND entity_id = '{price_key}'"
        ),
    ] {
        let witness = database.work.begin().await?;
        assert_eq!(witness.execute_unprepared(&sql).await?.rows_affected(), 1);
        assert!(matches!(
            lock_delivered_base_price_index_link_plan(&witness, destination, &frozen).await,
            Err(BasePriceIndexLinkFenceError::NotDelivered)
        ));
        witness.rollback().await?;
    }

    let mut children = BTreeMap::<Uuid, Vec<LinkedEntityKey>>::new();
    let mut records = Vec::new();
    for row in plan.variants() {
        assert!(row.target.is_some());
        children
            .entry(row.product_id)
            .or_default()
            .push(LinkedEntityKey {
                schema: variant_schema.clone(),
                entity_id: row.variant_id,
                locale: None,
            });
        records.push(record(
            &variant_schema,
            row.variant_id,
            prices.clone(),
            row.target.iter().cloned().collect(),
        ));
    }
    records.extend(children.into_iter().map(|(product_id, targets)| {
        record(&product_schema, product_id, variants.clone(), targets)
    }));
    for record in records {
        mutation_store
            .apply(
                &registry,
                &MutationDelivery::from_event(
                    "m8-current-price-order",
                    IndexMutation::Upsert {
                        event_id: Uuid::new_v4(),
                        record,
                    },
                )?,
            )
            .await?;
    }

    let path = |field| -> TestResult<_> {
        Ok(FieldPath::linked(
            [variants.clone(), prices.clone()],
            FieldName::new(field)?,
        ))
    };
    let amount = path("amount")?;
    let price_scope = FilterExpr::AnyLinked {
        link: prices.clone(),
        predicate: Box::new(FilterExpr::And(vec![
            FilterExpr::Eq(path("channel_id")?, IndexValue::Uuid(CHANNEL_A_ID)),
            FilterExpr::Eq(
                path("channel_slug")?,
                IndexValue::String(CHANNEL.to_owned()),
            ),
            FilterExpr::Eq(
                path("currency_code")?,
                IndexValue::String(CURRENCY.to_owned()),
            ),
        ])),
    };
    let variant_scope = |allowed: &[Uuid]| FilterExpr::AnyLinked {
        link: variants.clone(),
        predicate: Box::new(FilterExpr::And(vec![
            FilterExpr::In(
                FieldPath::linked([variants.clone()], id.clone()),
                allowed.iter().copied().map(IndexValue::Uuid).collect(),
            ),
            price_scope.clone(),
        ])),
    };
    let allowed = [VARIANT_A_ID, VARIANT_B_ID];
    let query = IndexQuery {
        scope: IndexQueryScope {
            tenant_id: TENANT_ID,
            locale: None,
        },
        schema: product_schema,
        fields: vec![FieldPath::new(id.clone())],
        filter: Some(variant_scope(&allowed)),
        order_by: vec![OrderExpr {
            field: amount,
            direction: OrderDirection::MinAsc,
        }],
        pagination: Pagination::Cursor {
            first: 1,
            after: None,
        },
        include_exact_count: true,
    };
    let port = PostgresIndexQueryPort::with_admissions(
        database.query.clone(),
        Arc::clone(&registry),
        admissions,
    );
    let all_variants = [VARIANT_A_ID, VARIANT_B_ID, EXTRA_VARIANT_ID];
    let mut unscoped = query.clone();
    unscoped.filter = Some(variant_scope(&all_variants));
    assert_pages(&port, unscoped, &owner_order(&frozen, &all_variants)).await?;
    let expected = owner_order(&frozen, &allowed);
    assert_eq!(
        expected,
        [
            (Decimal::new(1525, 2), PRODUCT_B_ID),
            (Decimal::new(2250, 2), PRODUCT_A_ID)
        ]
    );
    assert_pages(&port, query.clone(), &expected).await?;
    let (stored_port, stored_query) =
        build_stored_price_product_query(database, &context, &allowed).await?;
    assert_pages(&stored_port, stored_query.clone(), &expected).await?;

    let visible = direct_ids().await?;
    assert_eq!(visible, [PRODUCT_B_ID, PRODUCT_A_ID]);
    assert_pages(
        &stored_port,
        restrict_to_direct_products(stored_query.clone(), &visible)?,
        &expected,
    )
    .await?;

    #[cfg(feature = "mod-inventory")]
    channel_stock_order::compare(
        database,
        &stored_port,
        &stored_query,
        &visible,
        &frozen,
        &context,
    )
    .await?;

    let shadow = scoped_connection(
        &database.database_url,
        &database.schema_name,
        "m8_price_shadow",
    )
    .await?;
    shadow.execute_unprepared(&format!(
        r#"CREATE TEMP TABLE pricing_base_price_revisions AS TABLE "{}".pricing_base_price_revisions"#,
        database.schema_name,
    )).await?;
    let shadow_port = PostgresIndexQueryPort::with_admissions(
        shadow,
        Arc::clone(&registry),
        port.admissions().clone(),
    );
    assert_ids_ordered(shadow_port.execute_query(query.clone()).await?, &[], 0);
    drop(shadow_port);

    database
        .writer
        .execute_unprepared(&format!(
            "UPDATE prices SET amount = 1250, amount_decimal = 12.50 WHERE id = '{price_a}'"
        ))
        .await?;
    let current = snapshot().await?;
    let fence = database.work.begin().await?;
    assert!(matches!(
        lock_base_price_index_link_plan(&fence, &plan).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));
    fence.rollback().await?;
    let fence = database.work.begin().await?;
    lock_base_price_index_link_plan(&fence, &plan_base_price_index_links(&current)?).await?;
    fence.rollback().await?;
    let stale = port.execute_query(query.clone()).await?;
    assert!(!stale.has_more);
    assert_ids_ordered(stale, &[PRODUCT_B_ID], 1);
    assert_ids_ordered(
        stored_port.execute_query(stored_query.clone()).await?,
        &[PRODUCT_B_ID],
        1,
    );
    // Refresh only Price. The same Product and Variant edges are still valid.
    apply_base_price_index_snapshot(&database.mutation, &current).await?;
    assert_ids_ordered(
        stored_port.execute_query(stored_query.clone()).await?,
        &[PRODUCT_B_ID],
        1,
    );
    publish_base_price_index_links(&database.mutation, destination, &current).await?;
    let expected = owner_order(&current, &allowed);
    assert_eq!(
        expected,
        [
            (Decimal::new(1250, 2), PRODUCT_A_ID),
            (Decimal::new(1525, 2), PRODUCT_B_ID)
        ]
    );
    assert_pages(&port, query.clone(), &expected).await?;
    assert_pages(&stored_port, stored_query.clone(), &expected).await?;

    let visible = direct_ids().await?;
    assert_eq!(visible, [PRODUCT_B_ID, PRODUCT_A_ID]);
    assert_pages(
        &stored_port,
        restrict_to_direct_products(stored_query.clone(), &visible)?,
        &expected,
    )
    .await?;

    // The fixture links only the alpha/USD scope. An unfiltered aggregate also
    // keeps Products with no eligible price, sorting them after priced Products.
    let mut include_unpriced = query.clone();
    include_unpriced.filter = None;
    database
        .writer
        .execute_unprepared(&format!(
            "DELETE FROM prices WHERE variant_id IN ('{VARIANT_A_ID}', '{EXTRA_VARIANT_ID}')
         AND currency_code = 'USD' AND (channel_slug = 'alpha' OR channel_slug IS NULL)"
        ))
        .await?;
    let absent = snapshot().await?;
    assert_eq!(
        owner_order(&absent, &all_variants),
        [(Decimal::new(1525, 2), PRODUCT_B_ID)]
    );
    assert_ids_ordered(
        port.execute_query(include_unpriced.clone()).await?,
        &[PRODUCT_B_ID],
        1,
    );

    // A deleted Price record is not in itself proof that the comparison graph
    // is current. Until its old edges are removed, A still cannot join the page.
    let witness = database.work.begin().await?;
    assert!(matches!(
        lock_delivered_base_price_index_link_plan(&witness, destination, &absent).await,
        Err(BasePriceIndexLinkFenceError::NotDelivered)
    ));
    witness.rollback().await?;
    apply_base_price_index_snapshot(&database.mutation, &absent).await?;
    publish_base_price_index_links(&database.mutation, destination, &absent).await?;
    assert_scope_edges(database, 3, 1).await?;
    assert_page_pair(
        &stored_port,
        stored_query.clone(),
        (Decimal::new(1525, 2), PRODUCT_B_ID),
        PRODUCT_A_ID,
    )
    .await?;

    assert_ids_ordered(
        port.execute_query(include_unpriced.clone()).await?,
        &[PRODUCT_B_ID],
        1,
    );
    let witness = database.work.begin().await?;
    let absent_plan =
        lock_delivered_base_price_index_link_plan(&witness, destination, &absent).await?;
    for row in absent_plan
        .variants()
        .iter()
        .filter(|row| row.product_id == PRODUCT_A_ID)
    {
        assert!(row.target.is_none());
        let mut variant = record(
            &variant_schema,
            row.variant_id,
            prices.clone(),
            row.target.iter().cloned().collect(),
        );
        variant.source_version = 2;
        mutation_store
            .apply_in_transaction(
                &witness,
                &registry,
                &MutationDelivery::from_event(
                    "m8-current-price-order",
                    IndexMutation::Upsert {
                        event_id: Uuid::new_v4(),
                        record: variant,
                    },
                )?,
            )
            .await?;
    }
    witness.commit().await?;
    assert_page_pair(
        &port,
        include_unpriced.clone(),
        (Decimal::new(1525, 2), PRODUCT_B_ID),
        PRODUCT_A_ID,
    )
    .await?;
    assert_ids_ordered(port.execute_query(query.clone()).await?, &[PRODUCT_B_ID], 1);

    // An actual zero is a priced match, not an absent amount.
    database
        .writer
        .execute_unprepared(&format!(
            "UPDATE prices SET amount = 0, amount_decimal = 0 WHERE variant_id = '{VARIANT_B_ID}'"
        ))
        .await?;
    let free = snapshot().await?;
    assert_eq!(
        owner_order(&free, &all_variants),
        [(Decimal::ZERO, PRODUCT_B_ID)]
    );
    assert_ids_ordered(
        port.execute_query(include_unpriced.clone()).await?,
        &[PRODUCT_A_ID],
        1,
    );
    let free_plan = plan_base_price_index_links(&free)?;
    let free_sku = free_plan
        .variants()
        .iter()
        .find(|row| row.variant_id == VARIANT_B_ID)
        .ok_or("missing zero-price SKU")?;
    assert!(free_sku.target.is_some());
    apply_base_price_index_snapshot(&database.mutation, &free).await?;
    assert_ids_ordered(port.execute_query(query).await?, &[PRODUCT_B_ID], 1);
    assert_page_pair(
        &port,
        include_unpriced,
        (Decimal::ZERO, PRODUCT_B_ID),
        PRODUCT_A_ID,
    )
    .await?;
    publish_base_price_index_links(&database.mutation, destination, &free).await?;
    assert_page_pair(
        &stored_port,
        stored_query.clone(),
        (Decimal::ZERO, PRODUCT_B_ID),
        PRODUCT_A_ID,
    )
    .await?;
    assert_link_amounts(
        &link_port,
        &link_query,
        &[
            (VARIANT_A_ID, None),
            (VARIANT_B_ID, Some(Decimal::ZERO)),
            (EXTRA_VARIANT_ID, None),
        ],
    )
    .await?;

    // Direct owns visibility. A zero-price Product hidden from alpha must not
    // enter the composed comparison, even with all of its Index links current.
    database
        .writer
        .execute_unprepared(&format!(
            r#"UPDATE products
               SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["beta"]}}}}'
               WHERE id = '{PRODUCT_B_ID}'"#
        ))
        .await?;
    let visible = direct_ids().await?;
    assert_eq!(visible, [PRODUCT_A_ID]);
    let page = stored_port
        .execute_query(restrict_to_direct_products(stored_query.clone(), &visible)?)
        .await?;
    assert!(!page.has_more && page.next_cursor.is_none());
    assert_ids_ordered(page, &[PRODUCT_A_ID], 1);

    // Missing a live edge or an absence tombstone is unknown, not no price.
    let free_key = base_price_index_entity_id(VARIANT_B_ID, CHANNEL_A_ID, CHANNEL, CURRENCY);
    let absent_key = base_price_index_entity_id(VARIANT_A_ID, CHANNEL_A_ID, CHANNEL, CURRENCY);
    database
        .writer
        .execute_unprepared(&format!(
            "DELETE FROM index_links WHERE tenant_id = '{TENANT_ID}'
           AND source_entity = 'variant-base-price-link' AND source_entity_id = '{free_key}';
         DELETE FROM index_entities WHERE tenant_id = '{TENANT_ID}'
           AND entity_name = 'variant-base-price' AND entity_id = '{absent_key}'"
        ))
        .await?;
    assert_link_amounts(&link_port, &link_query, &[(EXTRA_VARIANT_ID, None)]).await?;
    assert_ids_ordered(stored_port.execute_query(stored_query).await?, &[], 0);

    database
        .writer
        .execute_unprepared(&format!(
            "UPDATE channels SET slug = 'renamed-alpha' WHERE id = '{CHANNEL_A_ID}'"
        ))
        .await?;
    let fence = database.work.begin().await?;
    assert!(matches!(
        lock_base_price_index_link_plan(&fence, &free_plan).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));
    fence.rollback().await?;
    Ok(())
}

// Direct has no price-sort option. Read its complete, deliberately tiny
// selection via the Product catalog port; Pricing supplies the price oracle.
async fn direct_product_ids(
    catalog: &CatalogService,
    context: &PortContext,
    category_id: Option<Uuid>,
) -> TestResult<Vec<Uuid>> {
    let mut ids = Vec::new();
    for page in 1..=2 {
        let result = catalog
            .list_filtered_published_products(
                context.clone(),
                FilteredPublishedProductsRequest {
                    brand_id: None,
                    locale: None,
                    fallback_locale: None,
                    public_channel_slug: Some(CHANNEL.to_owned()),
                    query: StorefrontProductListQuery {
                        category_id,
                        ..Default::default()
                    }
                    .with_pagination(page, 1),
                },
            )
            .await?;
        ids.extend(result.items.into_iter().map(|item| item.id));
        if !result.has_next {
            assert_eq!(ids.len() as u64, result.total);
            assert_eq!(
                ids.iter().copied().collect::<BTreeSet<_>>().len(),
                ids.len()
            );
            return Ok(ids);
        }
    }
    Err("Direct selection exceeded the fixture's bounded catalog".into())
}

fn restrict_to_direct_products(mut query: IndexQuery, ids: &[Uuid]) -> TestResult<IndexQuery> {
    let scope = query
        .filter
        .take()
        .ok_or("expected matching Variant scope")?;
    query.filter = Some(FilterExpr::And(vec![
        FilterExpr::In(
            FieldPath::new(FieldName::new("id")?),
            ids.iter().copied().map(IndexValue::Uuid).collect(),
        ),
        scope,
    ]));
    Ok(query)
}

// Build a disposable Product root from the real owner's Variant membership.
// The root points into the real scoped Price projection without rewriting Product.
async fn build_stored_price_product_query(
    database: &TestDatabase,
    context: &PortContext,
    allowed: &[Uuid],
) -> TestResult<(PostgresIndexQueryPort, IndexQuery)> {
    let product = PostgresProductVariantReplay::new(database.source.clone());
    let owners = product
        .scan_variant_replay(
            context
                .clone()
                .with_claim(PRODUCT_VARIANT_REPLAY_READ_CLAIM),
            ProductVariantReplayScan {
                after_variant_id: None,
                limit: 8,
            },
        )
        .await?;
    assert!(
        owners.next_after_variant_id.is_none(),
        "fixture membership must fit the owner page"
    );
    let mut members = Vec::new();
    for row in owners.entries {
        assert_eq!(row.tenant_id, TENANT_ID);
        let ProductVariantReplayState::Live(owner_row) = row.state else {
            return Err("fixture Variant must be live in Product".into());
        };
        members.push((owner_row.product_id, row.variant_id));
    }
    assert_eq!(
        members.iter().map(|row| row.0).collect::<BTreeSet<_>>(),
        BTreeSet::from([PRODUCT_A_ID, PRODUCT_B_ID]),
    );
    build_stored_price_product_query_for_members(database, allowed, members).await
}

async fn build_stored_price_product_query_for_members(
    database: &TestDatabase,
    allowed: &[Uuid],
    members: Vec<(Uuid, Uuid)>,
) -> TestResult<(PostgresIndexQueryPort, IndexQuery)> {
    let root_schema = comparison_schema("product-price-order")?;
    let scope_schema = base_price_link_index_schema()?;
    let scopes = LinkName::new("price_scopes")?;
    let price = LinkName::new("price")?;
    let id = FieldName::new("id")?;
    let root = IndexSchema {
        reference: root_schema.clone(),
        locale_mode: LocaleMode::None,
        fields: vec![IndexField {
            name: id.clone(),
            value_type: IndexValueType::Uuid,
            nullable: false,
            cardinality: FieldCardinality::One,
            selectable: true,
            filterable: true,
            sortable: false,
        }],
        links: vec![IndexLink {
            name: scopes.clone(),
            source_fields: vec![id.clone()],
            target_schema: scope_schema.reference.clone(),
            target_fields: vec![FieldName::new("variant_id")?],
            cardinality: LinkCardinality::Many,
        }],
    };
    let mut registry = SchemaRegistry::new();
    registry.register_batch([
        root.clone(),
        scope_schema.clone(),
        base_price_index_schema()?,
    ])?;
    PostgresSchemaRegistrationStore::new(database.mutation.clone())
        .register(TENANT_ID, &root)
        .await?;
    let mut products = BTreeMap::<Uuid, Vec<LinkedEntityKey>>::new();
    for (product_id, variant_id) in members {
        products
            .entry(product_id)
            .or_default()
            .push(LinkedEntityKey {
                schema: scope_schema.reference.clone(),
                entity_id: base_price_index_entity_id(variant_id, CHANNEL_A_ID, CHANNEL, CURRENCY),
                locale: None,
            });
    }
    let store = PostgresMutationStore::new(database.mutation.clone());
    for (product_id, targets) in products {
        store
            .apply(
                &registry,
                &MutationDelivery::from_event(
                    "m8-stored-price-product-comparison",
                    IndexMutation::Upsert {
                        event_id: Uuid::new_v4(),
                        record: IndexRecord {
                            key: EntityKey {
                                tenant_id: TENANT_ID,
                                schema: root_schema.clone(),
                                entity_id: product_id,
                                locale: None,
                            },
                            source_version: 1,
                            fields: BTreeMap::from([(id.clone(), IndexValue::Uuid(product_id))]),
                            links: vec![IndexLinkValue {
                                name: scopes.clone(),
                                targets,
                            }],
                        },
                    },
                )?,
            )
            .await?;
    }
    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    register_base_price_query_admission(&mut admissions)?;
    register_base_price_link_query_admission(&mut admissions)?;
    admissions.require_current_link_targets("product", root_schema.clone())?;
    let query = IndexQuery {
        scope: IndexQueryScope {
            tenant_id: TENANT_ID,
            locale: None,
        },
        schema: root_schema,
        fields: vec![FieldPath::new(id)],
        filter: Some(stored_price_scope(scopes.clone(), allowed, None)?),
        order_by: vec![OrderExpr {
            field: FieldPath::linked([scopes, price], FieldName::new("amount")?),
            direction: OrderDirection::MinAsc,
        }],
        pagination: Pagination::Cursor {
            first: 1,
            after: None,
        },
        include_exact_count: true,
    };
    Ok((
        PostgresIndexQueryPort::with_admissions(
            database.query.clone(),
            Arc::new(registry),
            admissions,
        ),
        query,
    ))
}

fn stored_price_scope(
    scopes: LinkName,
    allowed: &[Uuid],
    ceiling: Option<Decimal>,
) -> TestResult<FilterExpr> {
    let field = |name| FieldName::new(name).map(|field| FieldPath::linked([scopes.clone()], field));
    let mut predicates = vec![
        FilterExpr::In(
            field("variant_id")?,
            allowed.iter().copied().map(IndexValue::Uuid).collect(),
        ),
        FilterExpr::Eq(field("channel_id")?, IndexValue::Uuid(CHANNEL_A_ID)),
        FilterExpr::Eq(
            field("channel_slug")?,
            IndexValue::String(CHANNEL.to_owned()),
        ),
        FilterExpr::Eq(
            field("currency_code")?,
            IndexValue::String(CURRENCY.to_owned()),
        ),
    ];
    if let Some(ceiling) = ceiling {
        predicates.push(FilterExpr::Lte(
            FieldPath::linked(
                [scopes.clone(), LinkName::new("price")?],
                FieldName::new("amount")?,
            ),
            IndexValue::Decimal(ceiling),
        ));
    }
    Ok(FilterExpr::AnyLinked {
        link: scopes,
        predicate: Box::new(FilterExpr::And(predicates)),
    })
}

fn scoped_price_link_read(
    database: &TestDatabase,
) -> TestResult<(PostgresIndexQueryPort, IndexQuery)> {
    let mut registry = SchemaRegistry::new();
    registry.register_batch([base_price_index_schema()?, base_price_link_index_schema()?])?;
    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    register_base_price_query_admission(&mut admissions)?;
    let schema = register_base_price_link_query_admission(&mut admissions)?;
    let port = PostgresIndexQueryPort::with_admissions(
        database.query.clone(),
        Arc::new(registry),
        admissions,
    );
    let root = |name| FieldName::new(name).map(FieldPath::new);
    let query = IndexQuery {
        scope: IndexQueryScope {
            tenant_id: TENANT_ID,
            locale: None,
        },
        schema,
        fields: vec![
            root("variant_id")?,
            FieldPath::linked([LinkName::new("price")?], FieldName::new("amount")?),
        ],
        filter: Some(FilterExpr::And(vec![
            FilterExpr::Eq(root("channel_id")?, IndexValue::Uuid(CHANNEL_A_ID)),
            FilterExpr::Eq(
                root("channel_slug")?,
                IndexValue::String(CHANNEL.to_owned()),
            ),
            FilterExpr::Eq(
                root("currency_code")?,
                IndexValue::String(CURRENCY.to_owned()),
            ),
        ])),
        order_by: vec![],
        pagination: Pagination::Offset {
            limit: 10,
            offset: 0,
        },
        include_exact_count: true,
    };
    Ok((port, query))
}

async fn assert_link_amounts(
    port: &PostgresIndexQueryPort,
    query: &IndexQuery,
    expected: &[(Uuid, Option<Decimal>)],
) -> TestResult<()> {
    let page = port.execute_query(query.clone()).await?;
    assert_eq!(page.exact_count, Some(expected.len() as u64));
    assert_eq!(page.items.len(), expected.len());
    let actual = page
        .items
        .iter()
        .map(|row| {
            let IndexValue::Uuid(id) = row.fields[0].value else {
                panic!("SKU identity missing")
            };
            let amount = match row.fields[1].value {
                IndexValue::Null => None,
                IndexValue::Decimal(amount) => Some(amount),
                ref other => panic!("invalid price projection: {other:?}"),
            };
            (id, amount)
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(actual, expected.iter().copied().collect());
    Ok(())
}

async fn assert_scope_edges(database: &TestDatabase, members: i64, links: i64) -> TestResult<()> {
    let counts = database.query.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT
          (SELECT count(*) FROM index_entities WHERE tenant_id = $1
           AND module_name = 'rustok-pricing' AND entity_name = 'variant-base-price-link'
           AND NOT is_deleted) AS members,
          (SELECT count(*) FROM index_links WHERE tenant_id = $1
           AND source_module = 'rustok-pricing' AND source_entity = 'variant-base-price-link'
           AND link_name = 'price' AND target_module = 'rustok-pricing'
           AND target_entity = 'variant-base-price' AND source_entity_id = target_entity_id) AS links",
        [TENANT_ID.into()],
    )).await?.ok_or("missing Price link counts")?;
    assert_eq!(
        (
            counts.try_get::<i64>("", "members")?,
            counts.try_get::<i64>("", "links")?
        ),
        (members, links)
    );
    Ok(())
}

async fn assert_owner_write_blocked(database: &TestDatabase, statement: &str) -> TestResult<()> {
    let writer = database.writer.begin().await?;
    writer
        .execute_unprepared("SET LOCAL lock_timeout = '80ms'")
        .await?;
    let error = writer
        .execute_unprepared(statement)
        .await
        .expect_err("owner write must wait");
    match error {
        DbErr::Exec(RuntimeErr::SqlxError(driver))
        | DbErr::Query(RuntimeErr::SqlxError(driver)) => {
            assert_eq!(
                driver
                    .as_database_error()
                    .and_then(|error| error.code())
                    .as_deref(),
                Some("55P03")
            );
        }
        error => panic!("expected an owner row lock, got {error}"),
    }
    writer.rollback().await?;
    Ok(())
}

fn comparison_schema(entity: &str) -> TestResult<SchemaRef> {
    Ok(SchemaRef {
        module: ModuleName::new("m8-current-price-order")?,
        entity: EntityName::new(entity)?,
        version: SchemaVersion::INITIAL,
    })
}

fn owner_order(
    snapshot: &StorefrontVariantBasePriceSnapshot,
    allowed: &[Uuid],
) -> Vec<(Decimal, Uuid)> {
    let mut minima = BTreeMap::<Uuid, Decimal>::new();
    for row in snapshot
        .items()
        .iter()
        .filter(|row| allowed.contains(&row.item.variant_id))
    {
        if let Some(price) = &row.item.price {
            minima
                .entry(row.item.product_id)
                .and_modify(|amount| *amount = (*amount).min(price.amount))
                .or_insert(price.amount);
        }
    }
    let mut sorted = minima
        .into_iter()
        .map(|(id, amount)| (amount, id))
        .collect::<Vec<_>>();
    sorted.sort_unstable();
    sorted
}

async fn assert_pages(
    port: &PostgresIndexQueryPort,
    query: IndexQuery,
    expected: &[(Decimal, Uuid)],
) -> TestResult<()> {
    let [first, (_, second_product)] = expected else {
        return Err("expected two owner prices".into());
    };
    assert_page_pair(port, query, *first, *second_product).await
}

async fn assert_page_pair(
    port: &PostgresIndexQueryPort,
    mut query: IndexQuery,
    (first_price, first_product): (Decimal, Uuid),
    second_product: Uuid,
) -> TestResult<()> {
    let first = port.execute_query(query.clone()).await?;
    let token = first
        .next_cursor
        .clone()
        .ok_or("expected a second product page")?;
    assert_ids_ordered(first, &[first_product], 2);
    assert_eq!(
        CursorCodec::decode_scoped_for_query(&token, &query, port.registry())?.order_values,
        [IndexValue::Decimal(first_price)],
    );
    query.pagination = Pagination::Cursor {
        first: 1,
        after: Some(token),
    };
    let second = port.execute_query(query).await?;
    assert!(second.next_cursor.is_none());
    assert_ids_ordered(second, &[second_product], 2);
    Ok(())
}
