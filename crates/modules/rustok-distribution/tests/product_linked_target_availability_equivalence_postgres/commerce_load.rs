//! Disposable PostgreSQL load gate for the actual embedded commerce comparison.
//! This does not measure the mounted storefront or declare a production SLO.
use std::time::Instant;

use rustok_inventory::services::public_channel::load_available_inventory_by_variant_for_public_channel;
use rustok_marketplace_listing::{
    BUYER_SELLER_MATCH_CLAIM, BuyerSellerCandidate, BuyerSellerMatchRequest,
    MAX_BUYER_SELLER_CANDIDATES, MarketplaceBuyerSellerMatchPort, MarketplaceBuyerSellerMatcher,
};
use rustok_marketplace_seller::MarketplaceSellerService;
use tokio::{sync::Barrier, task::JoinSet};

use super::{channel_stock_order::composed_query, *};

const PRODUCTS: usize = 512;
const SELECTED: usize = MAX_BUYER_SELLER_CANDIDATES;
const CLIENTS: usize = 8;
const JOURNEYS_PER_CLIENT: usize = 5;
const PAGE_SIZE: usize = 16;
const MAX_PRICE_CENTS: i64 = 1442;
const PRICE_BATCH: usize = 32; // Below the Pricing owner’s bounded Product batch limit.
const CATEGORY: Uuid = Uuid::from_u128(0x941);
const SELLER: Uuid = Uuid::from_u128(0x942);
const RIVAL: Uuid = Uuid::from_u128(0x943);
const ALPHA: Uuid = Uuid::from_u128(0x944);
const BETA: Uuid = Uuid::from_u128(0x945);
const STORAGE: Uuid = Uuid::from_u128(0x946);
const MARKET: &str = "load-market";

fn fixture_id(kind: u128, n: usize) -> Uuid {
    Uuid::from_u128((kind << 96) | n as u128)
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL; opt in via the M8 --commerce-load runner"]
async fn postgres_full_commerce_query_under_bounded_load() -> TestResult<()> {
    if !matches!(
        env::var("RUSTOK_INDEX_M8_COMMERCE_LOAD").as_deref(),
        Ok("1")
    ) || env::var(DATABASE_ENV).is_err()
    {
        return Err(
            "run this profile with bash scripts/verify/run-index-m8-evidence.sh --commerce-load"
                .into(),
        );
    }
    let db = TestDatabase::setup()
        .await?
        .ok_or("commerce load requires PostgreSQL")?;
    let result = exercise(&db).await;
    let cleanup = db.cleanup().await;
    result?;
    cleanup
}

async fn exercise(db: &TestDatabase) -> TestResult<()> {
    seed(db).await?;
    let context = PortContext::new(
        TENANT_ID.to_string(),
        PortActor::service("m8-commerce-load"),
        "en",
        "m8-commerce-load",
    )
    .with_channel(CHANNEL)
    .with_deadline(Duration::from_secs(10))
    .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
    .with_claim(BUYER_SELLER_MATCH_CLAIM);
    let pricing = PricingService::new(db.source.clone(), events());
    let mut members = Vec::new();
    let products = (1..=PRODUCTS).map(|n| fixture_id(1, n)).collect::<Vec<_>>();
    for chunk in products.chunks(PRICE_BATCH) {
        let snapshot = pricing
            .read_storefront_variant_base_price_snapshot(
                context.clone(),
                chunk.to_vec(),
                String::from(CURRENCY),
            )
            .await?;
        assert_eq!(snapshot.items().len(), chunk.len());
        for row in snapshot.items() {
            members.push((row.item.product_id, row.item.variant_id));
        }
        publish(db, &snapshot).await?;
    }
    assert_eq!(
        members,
        (1..=PRODUCTS)
            .map(|n| (fixture_id(1, n), fixture_id(2, n)))
            .collect::<Vec<_>>()
    );
    let (template, query) =
        build_stored_price_product_query_for_members(db, &[fixture_id(2, 1)], members).await?;
    // Fresh disposable tables would otherwise depend on the timing of
    // PostgreSQL's auto-analyze, which is not part of the measured workload.
    db.writer
        .execute_unprepared(
            "ANALYZE index_entities, index_links, index_schemas, products, product_translations,
         product_variants, channels, prices, pricing_base_price_revisions, stock_locations,
         inventory_items, inventory_levels, marketplace_sellers, marketplace_listings,
         marketplace_listing_terms, taxonomy_category_hierarchy, taxonomy_terms",
        )
        .await?;
    // Determine each wave independently from the seeded business facts. Every
    // client checks IDs, all page totals and every cursor against this oracle.
    run_wave(db, &context, &template, &query, false).await?;

    db.writer.execute_unprepared(&format!(
        r#"
        UPDATE prices SET amount = 1, amount_decimal = 0.01 WHERE id = '{}';
        UPDATE marketplace_listings SET status = 'suspended' WHERE id = '{}';
        UPDATE stock_locations
            SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["{CHANNEL}"]}}}}'::jsonb
            WHERE tenant_id = '{TENANT_ID}' AND id = '{BETA}';
        "#, fixture_id(4, 2), fixture_id(7, 1)
    )).await?;
    let changed = pricing
        .read_storefront_variant_base_price_snapshot(
            context.clone(),
            vec![fixture_id(1, 2)],
            String::from(CURRENCY),
        )
        .await?;
    publish(db, &changed).await?;
    run_wave(db, &context, &template, &query, true).await
}

fn events() -> TransactionalEventBus {
    TransactionalEventBus::new(Arc::new(MemoryTransport::new()))
}

async fn publish(
    db: &TestDatabase,
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> TestResult<()> {
    prepare_base_price_index_link_plan(&db.mutation, STORAGE, snapshot).await?;
    publish_base_price_index_links(&db.mutation, STORAGE, snapshot).await?;
    Ok(())
}

async fn seed(db: &TestDatabase) -> TestResult<()> {
    let manager = SchemaManager::new(&db.migration);
    for migration in rustok_region::migrations::migrations()
        .into_iter()
        .chain(rustok_pricing::migrations::migrations())
        .chain(rustok_marketplace_seller::migrations::migrations())
        .chain(rustok_marketplace_listing::migrations::migrations())
    {
        migration.up(&manager).await?;
    }
    let inventory = rustok_inventory::migrations::migrations()
        .into_iter()
        .find(|step| step.name() == "m20250130_000016_create_commerce_inventory")
        .ok_or("missing Inventory storage migration")?;
    inventory.up(&manager).await?;
    db.writer.execute_unprepared(&format!(r#"
        BEGIN;
        CREATE TEMP TABLE load_fixture ON COMMIT DROP AS
            SELECT n, product_id, variant_id, translation_id, price_id, item_id, level_id, listing_id
            FROM generate_series(1, {PRODUCTS}) n
            CROSS JOIN LATERAL (
                SELECT ('00000001-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS product_id,
                       ('00000002-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS variant_id,
                       ('00000003-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS translation_id,
                       ('00000004-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS price_id,
                       ('00000005-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS item_id,
                       ('00000006-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS level_id,
                       ('00000007-0000-0000-0000-' || lpad(to_hex(n), 12, '0'))::uuid AS listing_id
            ) ids;
        INSERT INTO taxonomy_terms (id, tenant_id, kind, scope_type, scope_value, canonical_key)
            VALUES ('{CATEGORY}', '{TENANT_ID}', 'category', 'module', 'product', 'product-category-{CATEGORY}');
        INSERT INTO taxonomy_category_hierarchy (term_id, tenant_id, parent_term_id, position)
            VALUES ('{CATEGORY}', '{TENANT_ID}', NULL, 0);
        INSERT INTO catalog_categories (id, tenant_id, code, path)
            VALUES ('{CATEGORY}', '{TENANT_ID}', 'm8load', 'm8load');
        INSERT INTO products (id, tenant_id, status, published_at, primary_category_id, metadata)
            SELECT product_id, '{TENANT_ID}', 'active', now(),
                   CASE WHEN n <= {SELECTED} THEN '{CATEGORY}'::uuid END, '{{}}'::jsonb
            FROM load_fixture;
        INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle)
            SELECT translation_id, product_id, '{TENANT_ID}', 'en', 'Load ' || n, 'm8-load-' || n FROM load_fixture;
        INSERT INTO product_variants (id, product_id, tenant_id, sku)
            SELECT variant_id, product_id, '{TENANT_ID}', 'm8-sku-' || n FROM load_fixture;
        INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
            SELECT price_id, variant_id, '{CURRENCY}', 1000+((n*17)%{PRODUCTS}), (1000+((n*17)%{PRODUCTS}))/100.0
            FROM load_fixture;
        INSERT INTO stock_locations (id, tenant_id, name, metadata) VALUES
            ('{ALPHA}', '{TENANT_ID}', 'Load alpha', '{{"channel_visibility":{{"allowed_channel_slugs":["alpha"]}}}}'),
            ('{BETA}', '{TENANT_ID}', 'Load beta', '{{"channel_visibility":{{"allowed_channel_slugs":["beta"]}}}}');
        INSERT INTO inventory_items (id, variant_id)
            SELECT item_id, variant_id FROM load_fixture;
        INSERT INTO inventory_levels (id, inventory_item_id, location_id, stocked_quantity, reserved_quantity)
            SELECT level_id, item_id, CASE WHEN n%5 = 0 THEN '{BETA}'::uuid ELSE '{ALPHA}'::uuid END, 3, 1
            FROM load_fixture;
        INSERT INTO marketplace_sellers (id, tenant_id, handle, status, onboarding_status) VALUES
            ('{SELLER}', '{TENANT_ID}', 'load-selected', 'active', 'approved'),
            ('{RIVAL}', '{TENANT_ID}', 'load-competitor', 'active', 'approved');
        INSERT INTO marketplace_listings
            (id, tenant_id, seller_id, master_product_id, master_variant_id, seller_sku, market_slug,
             channel_slug, status, approval_status, current_terms_version, published_at)
            SELECT listing_id, '{TENANT_ID}', CASE WHEN n%3 = 0 THEN '{RIVAL}'::uuid ELSE '{SELLER}'::uuid END,
                   product_id, variant_id, 'load-listing-' || n, '{MARKET}', '{CHANNEL}', 'active', 'approved', 1, now()
            FROM load_fixture;
        INSERT INTO marketplace_listing_terms (id, tenant_id, listing_id, version, pricing_reference, inventory_reference)
            SELECT listing_id, '{TENANT_ID}', listing_id, 1, 'price-reference', 'stock-reference' FROM load_fixture;
        INSERT INTO index_storage_identity (singleton, storage_id) VALUES (true, '{STORAGE}');
        COMMIT;
    "#)).await?;
    Ok(())
}

#[allow(
    clippy::print_stdout,
    reason = "the one-command evidence runner retains these measurements"
)]
async fn run_wave(
    db: &TestDatabase,
    context: &PortContext,
    template: &PostgresIndexQueryPort,
    query: &IndexQuery,
    changed: bool,
) -> TestResult<()> {
    let mut expected = (1..=SELECTED)
        .filter(|&n| n % 3 != 0 && if changed { n != 1 } else { n % 5 != 0 })
        .map(|n| {
            (
                Decimal::new(
                    if changed && n == 2 {
                        1
                    } else {
                        (1000 + (n * 17) % PRODUCTS) as i64
                    },
                    2,
                ),
                fixture_id(1, n),
            )
        })
        .filter(|(amount, _)| *amount <= Decimal::new(MAX_PRICE_CENTS, 2))
        .collect::<Vec<_>>();
    expected.sort_unstable();
    let expected = Arc::new(expected);
    let barrier = Arc::new(Barrier::new(CLIENTS + 1));
    let mut workers = Vec::new();
    for client in 0..CLIENTS {
        // Give each client independent PostgreSQL sessions. Sharing the
        // fixture's one-connection pool would serialize the entire profile.
        let owner = scoped_connection(
            &db.database_url,
            &db.schema_name,
            &format!("m8_load_owner_{client}"),
        )
        .await?;
        let index = scoped_connection(
            &db.database_url,
            &db.schema_name,
            &format!("m8_load_index_{client}"),
        )
        .await?;
        workers.push((owner, index));
    }
    let mut registry = SchemaRegistry::new();
    registry.register_batch(template.registry().iter().map(|entry| entry.schema.clone()))?;
    let registry = Arc::new(registry);
    let mut tasks = JoinSet::new();
    for (owner, index) in workers {
        let ctx = context.clone();
        let query = query.clone();
        let expected = Arc::clone(&expected);
        let barrier = Arc::clone(&barrier);
        let port = PostgresIndexQueryPort::with_admissions(
            index,
            Arc::clone(&registry),
            template.admissions().clone(),
        );
        let catalog = CatalogService::new(owner.clone(), events()).with_taxonomy_port(
            rustok_distribution::in_process_product_taxonomy_port(owner.clone()),
        );
        let pricing = PricingService::new(owner.clone(), events());
        let seller = MarketplaceBuyerSellerMatcher::new(
            owner.clone(),
            Arc::new(MarketplaceSellerService::new(owner, events())),
        );
        tasks.spawn(async move {
            barrier.wait().await;
            let mut samples = Vec::new();
            for _ in 0..JOURNEYS_PER_CLIENT {
                let started = Instant::now();
                journey(&catalog, &pricing, &seller, &port, &ctx, &query, &expected).await?;
                samples.push(started.elapsed());
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(samples)
        });
    }
    let began = Instant::now();
    barrier.wait().await;
    let mut samples = Vec::new();
    while let Some(result) = tasks.join_next().await {
        samples.extend(result??);
    }
    assert_eq!(samples.len(), CLIENTS * JOURNEYS_PER_CLIENT);
    samples.sort_unstable();
    let percentile =
        |p: usize| samples[(samples.len() * p).div_ceil(100) - 1].as_secs_f64() * 1000.0;
    let pages = samples.len() * expected.len().div_ceil(PAGE_SIZE);
    println!(
        "M8_COMMERCE_LOAD wave={} clients={CLIENTS} indexed={PRODUCTS} candidates={SELECTED} matched={} journeys={} pages={pages} p50_ms={:.2} p95_ms={:.2} elapsed_ms={:.2}",
        if changed { "after_changes" } else { "baseline" },
        expected.len(),
        samples.len(),
        percentile(50),
        percentile(95),
        began.elapsed().as_secs_f64() * 1000.0,
    );
    Ok(())
}

async fn journey(
    catalog: &CatalogService,
    pricing: &PricingService,
    seller: &MarketplaceBuyerSellerMatcher,
    port: &PostgresIndexQueryPort,
    ctx: &PortContext,
    template: &IndexQuery,
    expected: &[(Decimal, Uuid)],
) -> TestResult<()> {
    let cutoff = Instant::now() + Duration::from_secs(10);
    let mut visible = Vec::new();
    let per_page = rustok_product::MAX_PUBLISHED_PRODUCTS_PER_PAGE;
    for page in 1..=SELECTED.div_ceil(per_page as usize) as u64 {
        let page = catalog
            .list_filtered_published_products(
                ctx.clone(),
                FilteredPublishedProductsRequest {
                    brand_id: None,
                    locale: None,
                    fallback_locale: None,
                    public_channel_slug: Some(CHANNEL.to_owned()),
                    query: StorefrontProductListQuery {
                        category_id: Some(CATEGORY),
                        ..Default::default()
                    }
                    .with_pagination(page, per_page),
                },
            )
            .await?;
        assert_eq!(page.total, SELECTED as u64);
        visible.extend(page.items.into_iter().map(|item| item.id));
        if !page.has_next {
            break;
        }
    }
    visible.sort_unstable();
    let expected_category = (1..=SELECTED).map(|n| fixture_id(1, n)).collect::<Vec<_>>();
    assert_eq!(visible, expected_category);
    // Setup verified exactly one native Variant per Product. The fixture's
    // fixed ID mapping builds the bounded input for the real seller port.
    let candidates = visible
        .iter()
        .map(|&product_id| BuyerSellerCandidate {
            product_id,
            variant_id: fixture_id(2, (product_id.as_u128() & u128::from(u64::MAX)) as usize),
        })
        .collect();
    let mut matching_variants = seller
        .match_buyer_seller_offers(
            ctx.clone(),
            BuyerSellerMatchRequest {
                seller_id: SELLER,
                market_slug: MARKET.into(),
                channel_slug: CHANNEL.into(),
                candidates,
            },
        )
        .await?
        .into_iter()
        .map(|m| m.candidate.variant_id)
        .collect::<Vec<_>>();

    // A scalar predicate through the Price link is not admitted inside
    // the Variant scope. Resolve the exact ceiling through the bounded native
    // Pricing reader first. Index still orders through its current Price links.
    let mut affordable = BTreeSet::new();
    for chunk in visible.chunks(PRICE_BATCH) {
        let batch = pricing
            .read_storefront_variant_base_prices(ctx.clone(), chunk.to_vec(), CURRENCY.to_owned())
            .await?;
        for row in batch {
            if row
                .price
                .is_some_and(|price| price.amount <= Decimal::new(MAX_PRICE_CENTS, 2))
            {
                affordable.insert(row.variant_id);
            }
        }
    }
    matching_variants.retain(|id| affordable.contains(id));

    let mut cursor = None;
    for (i, chunk) in expected.chunks(PAGE_SIZE).enumerate() {
        let mut query = template.clone();
        query.pagination = Pagination::Cursor {
            first: PAGE_SIZE as u32,
            after: cursor.take(),
        };
        let visible = visible.clone();
        let matching_variants = matching_variants.clone();
        let (page, bound_query) = {
            // Build the Index query using live Inventory in the same
            // PostgreSQL snapshot as page and exact-count execution.
            let (keep_query, bound_query) = tokio::sync::oneshot::channel();
            let page = port
                .execute_query_from_snapshot(cutoff, move |tx| {
                    Box::pin(async move {
                        let quantities = load_available_inventory_by_variant_for_public_channel(
                            tx,
                            TENANT_ID,
                            &matching_variants,
                            Some(CHANNEL),
                        )
                        .await?;
                        let query =
                            composed_query(&query, &visible, &matching_variants, &quantities)
                                .map_err(|err| DbErr::Custom(err.to_string()))?;
                        keep_query
                            .send(query.clone())
                            .map_err(|_| DbErr::Custom("missing profile query receiver".into()))?;
                        Ok(query)
                    })
                })
                .await?;
            (page, bound_query.await?)
        };
        let has_more = (i + 1) * PAGE_SIZE < expected.len();
        assert_eq!(page.has_more, has_more);
        cursor = page.next_cursor.clone();
        assert_eq!(cursor.is_some(), has_more);
        assert_ids_ordered(
            page,
            &chunk.iter().map(|row| row.1).collect::<Vec<_>>(),
            expected.len() as u64,
        );
        if let Some(token) = cursor.as_ref() {
            assert_eq!(
                CursorCodec::decode_scoped_for_query(token, &bound_query, port.registry())?
                    .order_values,
                [IndexValue::Decimal(
                    chunk.last().ok_or("empty expected page")?.0
                )]
            );
        }
    }
    Ok(())
}
