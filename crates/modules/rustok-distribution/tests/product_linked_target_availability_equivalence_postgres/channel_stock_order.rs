//! Bounded, non-serving comparison with Inventory's native channel-scoped quantity.
use std::time::Instant;

use rustok_inventory::services::public_channel::load_available_inventory_by_variant_for_public_channel;

use super::*;

#[cfg(feature = "mod-marketplace_listing")]
#[path = "seller_stock_order.rs"]
pub(super) mod seller_stock_order;

const CHANNEL_B: &str = "beta";
pub(super) const ALPHA_LOCATION: Uuid = Uuid::from_u128(720);
pub(super) const OTHER_LOCATION: Uuid = Uuid::from_u128(721);
pub(super) const VARIANTS: [Uuid; 3] = [VARIANT_A_ID, VARIANT_B_ID, EXTRA_VARIANT_ID];

pub(super) async fn compare(
    database: &TestDatabase,
    port: &PostgresIndexQueryPort,
    query: &IndexQuery,
    visible: &[Uuid],
    prices: &StorefrontVariantBasePriceSnapshot,
    context: &PortContext,
) -> TestResult<()> {
    seed_inventory(&database.writer).await?;
    let sku_candidates = [EXTRA_VARIANT_ID, VARIANT_B_ID];
    let inventory_product =
        rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
            rustok_product::in_process_product_variant_inventory_transaction_port(),
        );
    let quantities = |channel: &'static str| {
        load_available_inventory_by_variant_for_public_channel(
            &database.source,
            TENANT_ID,
            &VARIANTS,
            Some(channel),
            &inventory_product,
        )
    };
    let before = quantities(CHANNEL).await?;
    assert_eq!(
        (
            before[&VARIANT_A_ID],
            before[&VARIANT_B_ID],
            before[&EXTRA_VARIANT_ID]
        ),
        (2, 1, 0)
    );
    assert_eq!(quantities(CHANNEL_B).await?[&EXTRA_VARIANT_ID], 4);

    let eligible = [VARIANT_A_ID, VARIANT_B_ID];
    let expected = owner_order(prices, &eligible);
    assert_eq!(
        expected,
        [
            (Decimal::new(1525, 2), PRODUCT_B_ID),
            (Decimal::new(2250, 2), PRODUCT_A_ID)
        ]
    );
    assert_pages(
        port,
        composed_query(query, visible, &VARIANTS, &before)?,
        &expected,
    )
    .await?;
    // A's SKU predicate matches only the cheap variant. Its sibling has
    // stock, but cannot satisfy the same Variant predicate on its behalf.
    let page = port
        .execute_query(composed_query(query, visible, &sku_candidates, &before)?)
        .await?;
    assert!(!page.has_more && page.next_cursor.is_none());
    assert_ids_ordered(page, &[PRODUCT_B_ID], 1);

    // Commit a location change between owner selection and Index evaluation.
    // A second owner read in the open snapshot must still see the old scope.
    let original = query.clone();
    let selected = visible.to_vec();
    let writer = database.writer.clone();
    let price_key = base_price_index_entity_id(VARIANT_B_ID, CHANNEL_A_ID, CHANNEL, CURRENCY);
    let page = port.execute_query_from_snapshot(
        Instant::now() + Duration::from_secs(10),
        move |tx| Box::pin(async move {
            let before = load_available_inventory_by_variant_for_public_channel(tx, TENANT_ID, &VARIANTS, Some(CHANNEL), &rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(rustok_product::in_process_product_variant_inventory_transaction_port())).await?;
            assert_eq!(before[&EXTRA_VARIANT_ID], 0);
            writer.execute_unprepared(&format!(
                r#"UPDATE stock_locations
                   SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["{CHANNEL}"]}}}}'::jsonb
                   WHERE tenant_id = '{TENANT_ID}' AND id = '{OTHER_LOCATION}';
                   UPDATE index_entities SET source_version = source_version + 1
                   WHERE tenant_id = '{TENANT_ID}' AND module_name = 'rustok-pricing'
                     AND entity_name = 'variant-base-price' AND entity_id = '{price_key}'"#
            )).await?;
            let pinned = load_available_inventory_by_variant_for_public_channel(tx, TENANT_ID, &VARIANTS, Some(CHANNEL), &rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(rustok_product::in_process_product_variant_inventory_transaction_port())).await?;
            assert_eq!(pinned, before);
            composed_query(&original, &selected, &sku_candidates, &pinned)
                .map_err(|error| DbErr::Custom(error.to_string()))
        }),
    ).await?;
    assert!(!page.has_more && page.next_cursor.is_none());
    assert_ids_ordered(page, &[PRODUCT_B_ID], 1);

    let after = quantities(CHANNEL).await?;
    // A query on a new snapshot sees that B's saved price is no longer
    // current. Restore the injected mismatch before the remaining checks.
    let live = port
        .execute_query(composed_query(query, visible, &sku_candidates, &after)?)
        .await?;
    assert_ids_ordered(live, &[PRODUCT_A_ID], 1);
    database
        .writer
        .execute_unprepared(&format!(
            "UPDATE index_entities SET source_version = source_version - 1
         WHERE tenant_id = '{TENANT_ID}' AND module_name = 'rustok-pricing'
           AND entity_name = 'variant-base-price' AND entity_id = '{price_key}'"
        ))
        .await?;
    assert_eq!(after[&EXTRA_VARIANT_ID], 4);
    assert_eq!(quantities(CHANNEL_B).await?[&EXTRA_VARIANT_ID], 0);
    let expected = owner_order(prices, &VARIANTS);
    assert_eq!(
        expected,
        [
            (Decimal::ONE, PRODUCT_A_ID),
            (Decimal::new(1525, 2), PRODUCT_B_ID)
        ]
    );
    assert_pages(
        port,
        composed_query(query, visible, &VARIANTS, &after)?,
        &expected,
    )
    .await?;
    assert_pages(
        port,
        composed_query(query, visible, &sku_candidates, &after)?,
        &expected,
    )
    .await?;
    // Product resolves the chosen Taxonomy category before the same
    // Variant scope is applied; B still has stock and price but is outside it.
    let category = Uuid::from_u128(728);
    database
        .writer
        .execute_unprepared(&format!(
        "INSERT INTO taxonomy_terms (id, tenant_id, kind, scope_type, scope_value, canonical_key)
         VALUES ('{category}', '{TENANT_ID}', 'category', 'module', 'product', 'product-category-{category}');
         INSERT INTO taxonomy_category_hierarchy (term_id, tenant_id, parent_term_id, position)
         VALUES ('{category}', '{TENANT_ID}', NULL, 0);
         INSERT INTO catalog_categories (id, tenant_id, code, path)
         VALUES ('{category}', '{TENANT_ID}', 'm8selected', 'm8selected');
         UPDATE products SET primary_category_id = '{category}' WHERE id = '{PRODUCT_A_ID}';"
    ))
        .await?;
    let catalog = CatalogService::new(
        database.source.clone(),
        TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
    );
    let catalog = catalog.with_taxonomy_port(
        rustok_distribution::in_process_product_taxonomy_port(database.source.clone()),
    );
    let eligible_products = direct_product_ids(&catalog, context, Some(category)).await?;
    assert_eq!(eligible_products, [PRODUCT_A_ID]);
    let page = port
        .execute_query(composed_query(
            query,
            &eligible_products,
            &sku_candidates,
            &after,
        )?)
        .await?;
    assert!(!page.has_more && page.next_cursor.is_none());
    assert_ids_ordered(page, &[PRODUCT_A_ID], 1);
    #[cfg(feature = "mod-marketplace_listing")]
    seller_stock_order::compare(database, port, query, visible, &eligible_products, &after).await?;
    Ok(())
}

pub(super) fn composed_query(
    original: &IndexQuery,
    visible: &[Uuid],
    candidates: &[Uuid],
    quantities: &std::collections::HashMap<Uuid, i32>,
) -> TestResult<IndexQuery> {
    composed_query_with_ceiling(original, visible, candidates, quantities, None)
}

pub(super) fn composed_query_with_ceiling(
    original: &IndexQuery,
    visible: &[Uuid],
    candidates: &[Uuid],
    quantities: &std::collections::HashMap<Uuid, i32>,
    ceiling: Option<Decimal>,
) -> TestResult<IndexQuery> {
    let FilterExpr::AnyLinked { link, .. } = original
        .filter
        .as_ref()
        .ok_or("missing stock comparison scope")?
    else {
        return Err("expected one Variant price scope".into());
    };
    let mut eligible = Vec::new();
    for variant in candidates {
        if *quantities
            .get(variant)
            .ok_or("missing native Inventory quantity")?
            > 0
        {
            eligible.push(*variant);
        }
    }
    let mut query = original.clone();
    // SKU eligibility enters the same existential as channel/currency and
    // the same MIN aggregate. A separate Product-level IN would be wrong.
    query.filter = Some(stored_price_scope(link.clone(), &eligible, ceiling)?);
    restrict_to_direct_products(query, visible)
}

pub(super) async fn seed_inventory(db: &DatabaseConnection) -> TestResult<()> {
    // Use the native Inventory storage and reader. Only these stock quantities
    // and the test location allowlists are fixtures; no mock supplies eligibility.
    let migration = rustok_inventory::migrations::migrations()
        .into_iter()
        .find(|step| step.name() == "m20250130_000016_create_commerce_inventory")
        .ok_or("missing Inventory storage migration")?;
    migration.up(&SchemaManager::new(db)).await?;
    let [a_item, b_item, extra_item, a_level, b_level, extra_level] =
        [722, 723, 724, 725, 726, 727].map(Uuid::from_u128);
    db.execute_unprepared(&format!(
        r#"INSERT INTO stock_locations (id, tenant_id, name, metadata) VALUES
            ('{ALPHA_LOCATION}', '{TENANT_ID}', 'Alpha stock',
             '{{"channel_visibility":{{"allowed_channel_slugs":["{CHANNEL}"]}}}}'::jsonb),
            ('{OTHER_LOCATION}', '{TENANT_ID}', 'Other stock',
             '{{"channel_visibility":{{"allowed_channel_slugs":["{CHANNEL_B}"]}}}}'::jsonb);
            INSERT INTO inventory_items (id, variant_id) VALUES
              ('{a_item}', '{VARIANT_A_ID}'), ('{b_item}', '{VARIANT_B_ID}'),
              ('{extra_item}', '{EXTRA_VARIANT_ID}');
            INSERT INTO inventory_levels (id, inventory_item_id, location_id, stocked_quantity, reserved_quantity)
            VALUES ('{a_level}', '{a_item}', '{ALPHA_LOCATION}', 3, 1),
                   ('{b_level}', '{b_item}', '{ALPHA_LOCATION}', 1, 0),
                   ('{extra_level}', '{extra_item}', '{OTHER_LOCATION}', 4, 0);"#
    )).await?;
    Ok(())
}
