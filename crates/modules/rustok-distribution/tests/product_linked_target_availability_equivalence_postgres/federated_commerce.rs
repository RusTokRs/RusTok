//! Bounded, non-serving comparison of owner stock and canonical Price rows on
//! two databases. Exercise fenced publication of canonical Price rows and
//! links, then check the bounded owner witness before Index page/count.
//! This is a comparison, not serving admission or a distributed snapshot.
#[cfg(feature = "mod-marketplace_listing")]
#[path = "federated_marketplace.rs"]
mod marketplace;

use std::{
    collections::{BTreeMap, HashMap},
    future,
    time::Instant,
};

use rustok_distribution::pricing_index::{
    BasePriceIndexLinkFenceError, base_price_link_index_schema,
    publish_base_price_index_scope_to_separate_store,
};
use rustok_index::{IndexQueryExecutionError, MutationApplyOutcome};
use rustok_inventory::services::public_channel::load_available_inventory_by_variant_for_public_channel;
use rustok_test_utils::{
    create_postgres_database, drop_postgres_database_if_exists, postgres_database_url,
    unique_postgres_database_name,
};
use tokio::sync::oneshot;

use super::{
    channel_stock_order::{OTHER_LOCATION, VARIANTS, seed_inventory},
    *,
};

#[tokio::test]
#[ignore = "requires disposable PostgreSQL with CREATE DATABASE; run by the M8 evidence runner"]
async fn standalone_index_compares_scoped_price_and_stock_before_pagination() -> TestResult<()> {
    let admin_url = env::var(DATABASE_ENV)?;
    if !(admin_url.starts_with("postgres://") || admin_url.starts_with("postgresql://")) {
        return Err("M8 commerce comparison requires explicit disposable PostgreSQL".into());
    }
    let index = TestDatabase::setup_with_product(false)
        .await?
        .ok_or("missing disposable Index database")?;
    let owner_name = unique_postgres_database_name("m8_commerce_owner");
    let result = async {
        create_postgres_database(&index.control, &owner_name).await?;
        let owner_url = postgres_database_url(&admin_url, &owner_name);
        let owner = connect(&owner_url).await?;
        let result = exercise(&owner, &index, &owner_url).await;
        owner.close().await?;
        result
    }
    .await;
    let owner_cleanup = drop_postgres_database_if_exists(&index.control, &owner_name).await;
    let index_cleanup = index.cleanup().await;
    result?;
    owner_cleanup?;
    index_cleanup
}

async fn exercise(
    owner: &DatabaseConnection,
    index: &TestDatabase,
    _owner_url: &str,
) -> TestResult<()> {
    create_migration_prerequisites(owner).await?;
    let manager = SchemaManager::new(owner);
    for step in rustok_channel::migrations::migrations()
        .into_iter()
        .chain(rustok_product::migrations::migrations())
        .chain(rustok_region::migrations::migrations())
        .chain(rustok_pricing::migrations::migrations())
    {
        step.up(&manager).await?;
    }
    seed_owner_rows(owner).await?;
    seed_m8_variant_and_translation(owner).await?;
    seed_inventory(owner).await?;
    const PRICE_B: Uuid = Uuid::from_u128(759);
    owner
        .execute_unprepared(&format!(
            "UPDATE products SET status = 'active', published_at = CURRENT_TIMESTAMP,
             metadata = '{{}}'::jsonb WHERE tenant_id = '{TENANT_ID}';
         INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal) VALUES
            ('{}', '{VARIANT_A_ID}', 'USD', 2250, 22.50),
            ('{}', '{EXTRA_VARIANT_ID}', 'USD', 0, 0.00);",
            Uuid::from_u128(758),
            Uuid::from_u128(760),
        ))
        .await?;
    assert!(!manager.has_table("index_entities").await?);
    let index_manager = SchemaManager::new(&index.query);
    for relation in ["products", "prices", "inventory_levels", "channels"] {
        assert!(
            !index_manager.has_table(relation).await?,
            "Index has owner relation {relation}"
        );
    }
    let events = TransactionalEventBus::new(Arc::new(MemoryTransport::new()));
    let pricing = PricingService::new(owner.clone(), events.clone());
    let product = CatalogService::new(owner.clone(), events);
    let context = PortContext::new(
        TENANT_ID.to_string(),
        PortActor::service("m8-standalone-commerce"),
        "en",
        "m8-standalone-commerce",
    )
    .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
    .with_claim(PRODUCT_VARIANT_REPLAY_READ_CLAIM)
    .with_channel(CHANNEL)
    .with_deadline(Duration::from_secs(10));
    let visible = direct_product_ids(&product, &context, None).await?;
    let prices = || {
        pricing.read_storefront_variant_base_price_snapshot(
            context.clone(),
            visible.clone(),
            CURRENCY.to_owned(),
        )
    };
    let stock = || {
        load_available_inventory_by_variant_for_public_channel(
            owner,
            TENANT_ID,
            &VARIANTS,
            Some(CHANNEL),
        )
    };
    let baseline = prices().await?;
    assert_eq!(
        baseline
            .items()
            .iter()
            .map(|row| row.item.variant_id)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(VARIANTS),
        "the bounded comparison must cover the entire candidate set"
    );
    let unpriced = baseline
        .items()
        .iter()
        .find(|row| row.item.variant_id == VARIANT_B_ID)
        .ok_or("missing never-priced SKU")?;
    assert_eq!(unpriced.base_price_revision, 1);
    assert!(unpriced.item.price.is_none());
    let owner_revision = || {
        owner.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT revision, refreshed_revision FROM pricing_base_price_revisions WHERE variant_id = $1",
            [VARIANT_B_ID.into()],
        ))
    };
    assert!(owner_revision().await?.is_none());
    let storage = Uuid::from_u128(761);
    index
        .mutation
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO index_storage_identity (singleton, storage_id) VALUES (true, $1)",
            [storage.into()],
        ))
        .await?;
    let budget = Duration::from_secs(10);
    let publish = async |snapshot: &StorefrontVariantBasePriceSnapshot| {
        publish_base_price_index_scope_to_separate_store(
            owner,
            &index.mutation,
            storage,
            snapshot,
            budget,
        )
        .await
    };

    let priced_only = pricing
        .read_storefront_variant_base_price_snapshot(
            context.clone(),
            vec![PRODUCT_A_ID],
            CURRENCY.into(),
        )
        .await?;
    assert!(matches!(
        publish_base_price_index_scope_to_separate_store(
            owner,
            &index.mutation,
            Uuid::new_v4(),
            &priced_only,
            budget,
        )
        .await,
        Err(BasePriceIndexLinkFenceError::Destination(_))
    ));
    index
        .mutation
        .execute_unprepared(
            "ALTER TABLE index_entities ADD CONSTRAINT refuse_test_price_link
         CHECK (entity_name <> 'variant-base-price-link')",
        )
        .await?;
    assert!(matches!(
        publish(&baseline).await,
        Err(BasePriceIndexLinkFenceError::Preparation(_))
    ));
    let pending = owner_revision().await?.ok_or("missing durable baseline")?;
    assert_eq!(pending.try_get::<i64>("", "revision")?, 1);
    assert_eq!(pending.try_get::<i64>("", "refreshed_revision")?, 0);
    for table in ["index_entities", "index_links", "index_inbox"] {
        let count = index
            .query
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                format!("SELECT count(*) AS count FROM {table}"),
            ))
            .await?
            .ok_or("missing Index rollback count")?
            .try_get::<i64>("", "count")?;
        assert_eq!(
            count, 0,
            "failed link publication left partial effects in {table}"
        );
    }
    index
        .mutation
        .execute_unprepared("ALTER TABLE index_entities DROP CONSTRAINT refuse_test_price_link")
        .await?;
    let first = publish(&baseline).await?;
    assert_eq!(first.len(), VARIANTS.len());
    assert!(
        first
            .iter()
            .all(|outcome| matches!(outcome, MutationApplyOutcome::Applied { .. }))
    );
    let retry = publish(&baseline).await?;
    assert_eq!(retry.len(), VARIANTS.len());
    assert!(
        retry
            .iter()
            .all(|outcome| matches!(outcome, MutationApplyOutcome::Duplicate { .. }))
    );
    let (registry, query) = build_query(index, &baseline).await?;
    let port = PostgresIndexQueryPort::new(index.query.clone(), Arc::clone(&registry));
    let quantities = stock().await?;
    assert_eq!(quantities[&EXTRA_VARIANT_ID], 0);
    compare_pages(
        &port,
        &query,
        &baseline,
        &quantities,
        &[(Decimal::new(2250, 2), PRODUCT_A_ID)],
    )
    .await?;

    owner
        .execute_unprepared(&format!(
            "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
             VALUES ('{PRICE_B}', '{VARIANT_B_ID}', 'USD', 1525, 15.25)"
        ))
        .await?;
    let initial = prices().await?;
    assert!(matches!(
        publish(&baseline).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));
    let stale = page(&port, stock_query(&query, &quantities)?, &initial).await;
    assert!(
        matches!(&stale, Err(IndexQueryExecutionError::Storage { operation: "owner read", details })
            if details.contains(STALE_WITNESS)),
        "{stale:?}"
    );
    let updated = publish(&initial).await?;
    assert_eq!(
        updated
            .iter()
            .filter(|outcome| matches!(
                outcome,
                MutationApplyOutcome::Applied { source_version: 2 }
            ))
            .count(),
        1
    );
    compare_pages(
        &port,
        &query,
        &initial,
        &quantities,
        &[
            (Decimal::new(1525, 2), PRODUCT_B_ID),
            (Decimal::new(2250, 2), PRODUCT_A_ID),
        ],
    )
    .await?;

    // Changing only location visibility makes the cheap sibling eligible.
    owner.execute_unprepared(&format!(
        r#"UPDATE stock_locations
           SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["{CHANNEL}"]}}}}'::jsonb
           WHERE tenant_id = '{TENANT_ID}' AND id = '{OTHER_LOCATION}'"#
    )).await?;
    let quantities = stock().await?;
    assert_eq!(quantities[&EXTRA_VARIANT_ID], 4);
    compare_pages(
        &port,
        &query,
        &initial,
        &quantities,
        &[
            (Decimal::ZERO, PRODUCT_A_ID),
            (Decimal::new(1525, 2), PRODUCT_B_ID),
        ],
    )
    .await?;

    #[cfg(feature = "mod-marketplace_listing")]
    let initial = {
        marketplace::exercise_offer_publication(
            owner,
            index,
            storage,
            _owner_url,
            (&port, &query, &initial),
            (&pricing, &context),
        )
        .await?;
        prices().await?
    };

    // Once the old witness is admitted, commit through the other connections
    // before the paused read gets to its SQL page or count.
    let (verified, wait_verified) = oneshot::channel();
    let (published, wait_published) = oneshot::channel();
    let stock_filtered = stock_query(&query, &quantities)?;
    let probe = PostgresIndexQueryPort::new(index.work.clone(), registry);
    let in_flight = page_after_witness(&port, stock_filtered.clone(), &initial, async move {
        verified
            .send(())
            .map_err(|_| DbErr::Custom("writer stopped before witness".into()))?;
        wait_published
            .await
            .map_err(|_| DbErr::Custom("writer stopped before publication".into()))
    });
    let write = async {
        wait_verified.await?;
        owner
            .execute_unprepared(&format!("DELETE FROM prices WHERE id = '{PRICE_B}'"))
            .await?;
        let current = prices().await?;
        let stale = page(&probe, stock_filtered.clone(), &current).await;
        assert!(
            matches!(&stale, Err(IndexQueryExecutionError::Storage { operation: "owner read", details })
                if details.contains(STALE_WITNESS)),
            "stale Price must prevent page and count: {stale:?}",
        );
        publish(&current).await?;
        published
            .send(())
            .map_err(|_| "admitted comparison stopped before publication")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(current)
    };
    let (in_flight, current) = tokio::join!(in_flight, write);
    let current = current?;
    let in_flight = in_flight?;
    assert_ids_ordered(in_flight.clone(), &[PRODUCT_A_ID], 2);
    let cursor = in_flight
        .next_cursor
        .expect("the pre-delete page can continue");
    assert!(in_flight.has_more);
    assert_eq!(
        CursorCodec::decode_scoped_for_query(&cursor, &stock_filtered, port.registry())?
            .order_values,
        [IndexValue::Decimal(Decimal::ZERO)],
    );

    // A fresh snapshot must no longer accept the old witness.
    let stale = page(&port, stock_filtered, &initial).await;
    assert!(
        matches!(&stale, Err(IndexQueryExecutionError::Storage { operation: "owner read", details })
            if details.contains(STALE_WITNESS)),
        "the old Price witness must not be reused: {stale:?}",
    );
    // An older snapshot cannot publish either the deleted price or its old link.
    assert!(matches!(
        publish(&initial).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));
    compare_pages(
        &port,
        &query,
        &current,
        &quantities,
        &[(Decimal::ZERO, PRODUCT_A_ID)],
    )
    .await?;

    owner
        .execute_unprepared(&format!(
            r#"UPDATE stock_locations
           SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["beta"]}}}}'::jsonb
           WHERE tenant_id = '{TENANT_ID}' AND id = '{OTHER_LOCATION}';
           UPDATE inventory_levels SET reserved_quantity = stocked_quantity
           WHERE inventory_item_id IN (
               SELECT id FROM inventory_items WHERE variant_id = '{VARIANT_A_ID}'
           )"#
        ))
        .await?;
    let after = stock().await?;
    assert_eq!(
        (
            after[&VARIANT_A_ID],
            after[&EXTRA_VARIANT_ID],
            after[&VARIANT_B_ID]
        ),
        (0, 0, 1)
    );
    let empty = page(&port, stock_query(&query, &after)?, &current).await?;
    assert!(!empty.has_more && empty.next_cursor.is_none());
    assert_ids_ordered(empty, &[], 0);

    exercise_retirement(
        owner,
        index,
        storage,
        &pricing,
        &context,
        (&port, &query, &current, &quantities),
    )
    .await?;

    Ok(())
}

// Continue the same commerce comparison with a priced SKU and a live,
// already-unpriced SKU. Both former memberships must disappear at once.
async fn exercise_retirement(
    owner: &DatabaseConnection,
    index: &TestDatabase,
    storage: Uuid,
    pricing: &PricingService,
    context: &PortContext,
    (port, query, previous, quantities): (
        &PostgresIndexQueryPort,
        &IndexQuery,
        &StorefrontVariantBasePriceSnapshot,
        &HashMap<Uuid, i32>,
    ),
) -> TestResult<()> {
    let publish = async |snapshot: &StorefrontVariantBasePriceSnapshot| {
        publish_base_price_index_scope_to_separate_store(
            owner,
            &index.mutation,
            storage,
            snapshot,
            Duration::from_secs(10),
        )
        .await
    };
    let product = PostgresProductVariantReplay::new(owner.clone());
    let zero_price = {
        let mut query = stock_query(query, quantities)?;
        let Some(FilterExpr::AnyLinked { link, predicate }) = query.filter.as_mut() else {
            return Err("missing stock predicate".into());
        };
        let FilterExpr::And(conditions) = predicate.as_mut() else {
            return Err("missing bounded stock scope".into());
        };
        conditions.push(FilterExpr::Lte(
            FieldPath::linked(
                [link.clone(), LinkName::new("price")?],
                FieldName::new("amount")?,
            ),
            IndexValue::Decimal(Decimal::ZERO),
        ));
        query
    };
    assert_ids_ordered(
        page(port, zero_price.clone(), previous).await?,
        &[PRODUCT_A_ID],
        1,
    );
    let removed = [VARIANT_B_ID, EXTRA_VARIANT_ID];
    let expected = previous
        .items()
        .iter()
        .filter(|row| removed.contains(&row.item.variant_id))
        .map(|row| (row.item.variant_id, row.base_price_revision + 1))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(expected.len(), 2);

    // Product B has no axes and must retain one default variant. Replace its
    // default within the same transaction instead of disabling that invariant.
    const REPLACEMENT: Uuid = Uuid::from_u128(839);
    let tx = owner.begin().await?;
    tx.execute_unprepared(&format!(
        "DELETE FROM product_variants WHERE id IN ('{VARIANT_B_ID}', '{EXTRA_VARIANT_ID}');
         INSERT INTO product_variants (id, product_id, tenant_id, sku)
         VALUES ('{REPLACEMENT}', '{PRODUCT_B_ID}', '{TENANT_ID}', 'replacement-b')"
    ))
    .await?;
    tx.commit().await?;
    let proof = pricing
        .prove_deleted_base_price_refreshes(&product, context.clone(), &expected)
        .await?;
    let snapshot = async |products| {
        pricing
            .read_storefront_variant_base_price_refresh_snapshot(
                context.clone(),
                products,
                CURRENCY.into(),
                &proof,
            )
            .await
    };
    let mixed = snapshot(vec![PRODUCT_A_ID]).await?;
    assert_eq!(mixed.deleted_revisions(), &expected);
    assert_eq!(mixed.items().len(), 1);

    let rejects_stale = async || {
        let observed = page(port, zero_price.clone(), &mixed).await;
        assert!(
            matches!(&observed, Err(IndexQueryExecutionError::Storage { operation: "owner read", details })
            if details.contains(STALE_WITNESS)),
            "{observed:?}"
        );
    };
    rejects_stale().await;
    let write = &index.mutation;
    write
        .execute_unprepared(
            "ALTER TABLE index_entities ADD CONSTRAINT reject_retired_price_link
         CHECK (entity_name <> 'variant-base-price-link' OR NOT is_deleted)",
        )
        .await?;
    assert!(matches!(
        publish(&mixed).await,
        Err(BasePriceIndexLinkFenceError::Preparation(_))
    ));
    // A late failure in the membership write rolls back the earlier Price
    // tombstones as well. Neither a false empty page nor a partial commit.
    rejects_stale().await;
    assert_ids_ordered(
        page(port, zero_price.clone(), previous).await?,
        &[PRODUCT_A_ID],
        1,
    );
    write
        .execute_unprepared("ALTER TABLE index_entities DROP CONSTRAINT reject_retired_price_link")
        .await?;

    let result = publish(&mixed).await?;
    assert_eq!(
        result
            .iter()
            .filter(|outcome| matches!(outcome, MutationApplyOutcome::Applied { .. }))
            .count(),
        2
    );
    let page_without_retired = page(port, zero_price, &mixed).await?;
    assert!(!page_without_retired.has_more && page_without_retired.next_cursor.is_none());
    assert_ids_ordered(page_without_retired, &[], 0);
    compare_pages(
        port,
        query,
        &mixed,
        quantities,
        &[(Decimal::new(2250, 2), PRODUCT_A_ID)],
    )
    .await?;

    let retired_only = snapshot(vec![]).await?;
    assert!(retired_only.items().is_empty());
    assert_eq!(retired_only.deleted_revisions(), &expected);
    assert_eq!(
        publish(&retired_only)
            .await?
            .iter()
            .filter(|outcome| matches!(outcome, MutationApplyOutcome::Duplicate { .. }))
            .count(),
        2
    );
    assert!(matches!(
        publish(previous).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));

    // Reuse the former unpriced SKU. Its new live empty edge supersedes the
    // deletion, while the old, authenticated retirement snapshot cannot replay.
    let tx = owner.begin().await?;
    tx.execute_unprepared(&format!(
        "DELETE FROM product_variants WHERE id = '{REPLACEMENT}';
         INSERT INTO product_variants (id, product_id, tenant_id, sku) VALUES
            ('{VARIANT_B_ID}', '{PRODUCT_B_ID}', '{TENANT_ID}', '{VARIANT_B_SKU}')"
    ))
    .await?;
    tx.commit().await?;
    assert!(matches!(
        publish(&retired_only).await,
        Err(BasePriceIndexLinkFenceError::NotCurrent)
    ));
    let recreated = pricing
        .read_storefront_variant_base_price_snapshot(
            context.clone(),
            vec![PRODUCT_B_ID],
            CURRENCY.into(),
        )
        .await?;
    assert_eq!(recreated.items().len(), 1);
    assert!(recreated.items()[0].item.price.is_none());
    assert_eq!(
        recreated.items()[0].base_price_revision,
        expected[&VARIANT_B_ID] + 1
    );
    assert_eq!(
        publish(&recreated).await?,
        vec![MutationApplyOutcome::Applied {
            source_version: u64::try_from(expected[&VARIANT_B_ID] + 1)?,
        }]
    );
    #[allow(clippy::print_stdout)]
    {
        println!("M8 retired SKU clears price and membership on the separate Index");
    }
    Ok(())
}

async fn build_query(
    index: &TestDatabase,
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> TestResult<(Arc<SchemaRegistry>, IndexQuery)> {
    let schema = comparison_schema("standalone-product-price")?;
    let price = base_price_index_schema()?;
    let scope = base_price_link_index_schema()?;
    let link = LinkName::new("prices")?;
    let id = FieldName::new("id")?;
    let variant = FieldName::new("variant_id")?;
    let root = IndexSchema {
        reference: schema.clone(),
        locale_mode: LocaleMode::None,
        fields: vec![IndexField {
            name: id.clone(),
            value_type: IndexValueType::Uuid,
            nullable: false,
            cardinality: FieldCardinality::One,
            selectable: true,
            filterable: false,
            sortable: false,
        }],
        links: vec![IndexLink {
            name: link.clone(),
            source_fields: vec![id.clone()],
            target_schema: scope.reference.clone(),
            target_fields: vec![variant],
            cardinality: LinkCardinality::Many,
        }],
    };
    let mut registry = SchemaRegistry::new();
    registry.register_batch([root.clone(), scope.clone(), price])?;
    PostgresSchemaRegistrationStore::new(index.mutation.clone())
        .register(TENANT_ID, &root)
        .await?;
    let mut roots = BTreeMap::<Uuid, Vec<LinkedEntityKey>>::new();
    for row in snapshot.items() {
        roots
            .entry(row.item.product_id)
            .or_default()
            .push(LinkedEntityKey {
                schema: scope.reference.clone(),
                entity_id: base_price_index_entity_id(
                    row.item.variant_id,
                    snapshot.channel_id(),
                    snapshot.channel_slug(),
                    snapshot.currency_code(),
                ),
                locale: None,
            });
    }
    let store = PostgresMutationStore::new(index.mutation.clone());
    for (product_id, targets) in roots {
        store
            .apply(
                &registry,
                &MutationDelivery::from_event(
                    "m8-standalone-price-comparison",
                    IndexMutation::Upsert {
                        event_id: Uuid::new_v4(),
                        record: IndexRecord {
                            key: EntityKey {
                                tenant_id: TENANT_ID,
                                schema: schema.clone(),
                                entity_id: product_id,
                                locale: None,
                            },
                            source_version: 1,
                            fields: BTreeMap::from([(id.clone(), IndexValue::Uuid(product_id))]),
                            links: vec![IndexLinkValue {
                                name: link.clone(),
                                targets,
                            }],
                        },
                    },
                )?,
            )
            .await?;
    }
    let query = IndexQuery {
        scope: IndexQueryScope {
            tenant_id: TENANT_ID,
            locale: None,
        },
        schema,
        fields: vec![FieldPath::new(id)],
        filter: None,
        order_by: vec![OrderExpr {
            field: FieldPath::linked([link, LinkName::new("price")?], FieldName::new("amount")?),
            direction: OrderDirection::MinAsc,
        }],
        pagination: Pagination::Cursor {
            first: 1,
            after: None,
        },
        include_exact_count: true,
    };
    Ok((Arc::new(registry), query))
}

fn stock_query(query: &IndexQuery, quantities: &HashMap<Uuid, i32>) -> TestResult<IndexQuery> {
    let mut query = query.clone();
    let link = LinkName::new("prices")?;
    let mut eligible = Vec::new();
    for variant in VARIANTS {
        if *quantities
            .get(&variant)
            .ok_or("incomplete Inventory batch")?
            > 0
        {
            eligible.push(IndexValue::Uuid(variant));
        }
    }
    let variant = FieldPath::linked([link.clone()], FieldName::new("variant_id")?);
    let sku = if eligible.is_empty() {
        // The fixture's complete candidate set is known. Exclude it explicitly
        // rather than sending an invalid empty IN or dropping the SKU filter.
        FilterExpr::Not(Box::new(FilterExpr::In(
            variant,
            VARIANTS.into_iter().map(IndexValue::Uuid).collect(),
        )))
    } else {
        FilterExpr::In(variant, eligible)
    };
    query.filter = Some(FilterExpr::AnyLinked {
        link: link.clone(),
        predicate: Box::new(FilterExpr::And(vec![
            sku,
            // Match an actual eligible price, including zero, not a confirmed absent edge.
            FilterExpr::Gte(
                FieldPath::linked([link, LinkName::new("price")?], FieldName::new("amount")?),
                IndexValue::Decimal(Decimal::ZERO),
            ),
        ])),
    });
    Ok(query)
}

const STALE_WITNESS: &str = "standalone Index price batch is not current";

async fn page(
    port: &PostgresIndexQueryPort,
    query: IndexQuery,
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> Result<IndexQueryPage, IndexQueryExecutionError> {
    page_after_witness(port, query, snapshot, future::ready(Ok(()))).await
}

async fn page_after_witness(
    port: &PostgresIndexQueryPort,
    query: IndexQuery,
    snapshot: &StorefrontVariantBasePriceSnapshot,
    after_witness: impl Future<Output = Result<(), DbErr>> + Send + 'static,
) -> Result<IndexQueryPage, IndexQueryExecutionError> {
    let snapshot = snapshot.clone();
    port.execute_query_from_snapshot(Instant::now() + Duration::from_secs(10), move |tx| {
        Box::pin(async move {
            let schema =
                base_price_index_schema().map_err(|error| DbErr::Custom(error.to_string()))?;
            let fingerprint = schema
                .fingerprint()
                .map_err(|error| DbErr::Custom(error.to_string()))?;
            // Validate the complete bounded Price witness in the same read-only
            // Index snapshot as page/count. No owner calls use this connection.
            for row in snapshot.items() {
                let key = base_price_index_entity_id(
                    row.item.variant_id,
                    snapshot.channel_id(),
                    snapshot.channel_slug(),
                    snapshot.currency_code(),
                );
                let expected = row.item.price.as_ref().map(|price| {
                    serde_json::json!({
                        "variant_id": IndexValue::Uuid(row.item.variant_id),
                        "channel_id": IndexValue::Uuid(snapshot.channel_id()),
                        "channel_slug": IndexValue::String(snapshot.channel_slug().to_owned()),
                        "currency_code": IndexValue::String(snapshot.currency_code().to_owned()),
                        "amount": IndexValue::Decimal(price.amount),
                    })
                });
                let matched = tx
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT entity_id FROM index_entities
                     WHERE tenant_id = $1 AND module_name = 'rustok-pricing'
                       AND entity_name = 'variant-base-price' AND schema_version = $2
                       AND schema_fingerprint = $3 AND entity_id = $4 AND locale_key = ''
                       AND source_version = $5 AND
                       (($6::jsonb IS NULL AND is_deleted AND payload IS NULL) OR
                        ($6::jsonb IS NOT NULL AND NOT is_deleted AND payload @> $6::jsonb))",
                        [
                            snapshot.tenant_id().into(),
                            i64::from(schema.reference.version.get()).into(),
                            fingerprint.to_string().into(),
                            key.into(),
                            row.base_price_revision.into(),
                            expected.into(),
                        ],
                    ))
                    .await?;
                let link = tx.query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT source.entity_id FROM index_entities source
                     WHERE source.tenant_id = $1 AND source.module_name = 'rustok-pricing'
                       AND source.entity_name = 'variant-base-price-link'
                       AND source.schema_version = $2 AND source.entity_id = $3 AND source.locale_key = ''
                       AND source.source_version = $4 AND NOT source.is_deleted
                       AND (SELECT count(*) FROM index_links edge WHERE edge.tenant_id = source.tenant_id
                             AND edge.source_module = source.module_name
                             AND edge.source_entity = source.entity_name
                             AND edge.source_schema_version = source.schema_version
                             AND edge.source_entity_id = source.entity_id AND edge.source_locale_key = ''
                           ) = CASE WHEN $5 THEN 1 ELSE 0 END
                       AND (NOT $5 OR EXISTS (
                           SELECT 1 FROM index_links edge WHERE edge.tenant_id = source.tenant_id
                             AND edge.source_module = source.module_name
                             AND edge.source_entity = source.entity_name
                             AND edge.source_schema_version = source.schema_version
                             AND edge.source_entity_id = source.entity_id AND edge.source_locale_key = ''
                             AND edge.source_version = source.source_version AND edge.link_name = 'price'
                             AND edge.target_module = source.module_name AND edge.target_entity = 'variant-base-price'
                             AND edge.target_schema_version = $2 AND edge.target_entity_id = $3
                             AND edge.target_locale_key = ''
                       ))",
                    [
                        snapshot.tenant_id().into(),
                        i64::from(schema.reference.version.get()).into(),
                        key.into(),
                        row.base_price_revision.into(),
                        row.item.price.is_some().into(),
                    ],
                )).await?;
                if matched.is_none() || link.is_none() {
                    return Err(DbErr::Custom(STALE_WITNESS.into()));
                }
            }
            for (&variant, &revision) in snapshot.deleted_revisions() {
                let key = base_price_index_entity_id(
                    variant, snapshot.channel_id(), snapshot.channel_slug(), snapshot.currency_code(),
                );
                let row = tx.query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT count(*) AS retired FROM index_entities retired
                     WHERE tenant_id = $1 AND module_name = 'rustok-pricing'
                       AND entity_name IN ('variant-base-price', 'variant-base-price-link')
                       AND schema_version = $2 AND entity_id = $3 AND locale_key = ''
                       AND source_version = $4 AND is_deleted AND payload IS NULL
                       AND NOT EXISTS (
                           SELECT 1 FROM index_links edge WHERE edge.tenant_id = retired.tenant_id
                             AND edge.source_module = retired.module_name
                             AND edge.source_entity = retired.entity_name
                             AND edge.source_schema_version = retired.schema_version
                             AND edge.source_entity_id = retired.entity_id
                             AND edge.source_locale_key = retired.locale_key
                       )",
                    [snapshot.tenant_id().into(), i64::from(schema.reference.version.get()).into(),
                     key.into(), revision.into()],
                )).await?;
                if row.and_then(|row| row.try_get::<i64>("", "retired").ok()) != Some(2) {
                    return Err(DbErr::Custom(STALE_WITNESS.into()));
                }
            }
            after_witness.await?;
            Ok(query)
        })
    })
    .await
}

async fn compare_pages(
    port: &PostgresIndexQueryPort,
    query: &IndexQuery,
    snapshot: &StorefrontVariantBasePriceSnapshot,
    quantities: &HashMap<Uuid, i32>,
    expected: &[(Decimal, Uuid)],
) -> TestResult<()> {
    let mut query = stock_query(query, quantities)?;
    if expected.is_empty() {
        let empty = page(port, query, snapshot).await?;
        assert!(!empty.has_more && empty.next_cursor.is_none());
        assert_ids_ordered(empty, &[], 0);
        return Ok(());
    }
    for (i, &(amount, product)) in expected.iter().enumerate() {
        let page = page(port, query.clone(), snapshot).await?;
        let has_more = i + 1 < expected.len();
        let cursor = page.next_cursor.clone();
        assert_eq!(page.has_more, has_more);
        assert_eq!(cursor.is_some(), has_more);
        assert_ids_ordered(page, &[product], expected.len() as u64);
        if let Some(token) = cursor {
            assert_eq!(
                CursorCodec::decode_scoped_for_query(&token, &query, port.registry())?.order_values,
                [IndexValue::Decimal(amount)]
            );
            query.pagination = Pagination::Cursor {
                first: 1,
                after: Some(token),
            };
        }
    }
    Ok(())
}
