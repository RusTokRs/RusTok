//! Bounded, non-serving comparison of owner stock and canonical Price rows on
//! two databases. A frozen Pricing witness is checked before Index page/count;
//! it is not a distributed snapshot or a remote publisher for Price links.
use std::{collections::HashMap, future, time::Instant};

use rustok_index::IndexQueryExecutionError;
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
        let owner = connect(&postgres_database_url(&admin_url, &owner_name)).await?;
        let result = exercise(&owner, &index).await;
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

async fn exercise(owner: &DatabaseConnection, index: &TestDatabase) -> TestResult<()> {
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
            ('{PRICE_B}', '{VARIANT_B_ID}', 'USD', 1525, 15.25),
            ('{}', '{EXTRA_VARIANT_ID}', 'USD', 100, 1.00);",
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
    let initial = prices().await?;
    assert_eq!(
        initial
            .items()
            .iter()
            .map(|row| row.item.variant_id)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(VARIANTS),
        "the bounded comparison must cover the entire candidate set"
    );
    apply_base_price_index_snapshot(&index.mutation, &initial).await?;
    let (registry, query) = build_query(index, &initial).await?;
    let port = PostgresIndexQueryPort::new(index.query.clone(), Arc::clone(&registry));

    let quantities = stock().await?;
    assert_eq!(quantities[&EXTRA_VARIANT_ID], 0);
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
            (Decimal::ONE, PRODUCT_A_ID),
            (Decimal::new(1525, 2), PRODUCT_B_ID),
        ],
    )
    .await?;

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
        apply_base_price_index_snapshot(&index.mutation, &current).await?;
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
        [IndexValue::Decimal(Decimal::ONE)],
    );

    // A fresh snapshot must no longer accept the old witness.
    let stale = page(&port, stock_filtered, &initial).await;
    assert!(
        matches!(&stale, Err(IndexQueryExecutionError::Storage { operation: "owner read", details })
            if details.contains(STALE_WITNESS)),
        "the old Price witness must not be reused: {stale:?}",
    );
    // An older snapshot must not resurrect the deleted price.
    apply_base_price_index_snapshot(&index.mutation, &initial).await?;
    compare_pages(
        &port,
        &query,
        &current,
        &quantities,
        &[(Decimal::ONE, PRODUCT_A_ID)],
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
    Ok(())
}

async fn build_query(
    index: &TestDatabase,
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> TestResult<(Arc<SchemaRegistry>, IndexQuery)> {
    let schema = comparison_schema("standalone-product-price")?;
    let price = base_price_index_schema()?;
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
            target_schema: price.reference.clone(),
            target_fields: vec![variant],
            cardinality: LinkCardinality::Many,
        }],
    };
    let mut registry = SchemaRegistry::new();
    registry.register_batch([root.clone(), price.clone()])?;
    PostgresSchemaRegistrationStore::new(index.mutation.clone())
        .register(TENANT_ID, &root)
        .await?;
    let mut roots = BTreeMap::<Uuid, Vec<LinkedEntityKey>>::new();
    for row in snapshot.items() {
        roots
            .entry(row.item.product_id)
            .or_default()
            .push(LinkedEntityKey {
                schema: price.reference.clone(),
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
            field: FieldPath::linked([link], FieldName::new("amount")?),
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
    query.filter = Some(FilterExpr::AnyLinked {
        link: link.clone(),
        predicate: Box::new(FilterExpr::In(
            FieldPath::linked([link], FieldName::new("variant_id")?),
            eligible,
        )),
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
                if matched.is_none() {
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
