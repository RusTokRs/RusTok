//! Bounded, non-serving comparison with Inventory's native channel-scoped quantity.
use rustok_inventory::services::public_channel::load_available_inventory_by_variant_for_public_channel;

use super::*;

const CHANNEL_B: &str = "beta";
const ALPHA_LOCATION: Uuid = Uuid::from_u128(720);
const OTHER_LOCATION: Uuid = Uuid::from_u128(721);
const VARIANTS: [Uuid; 3] = [VARIANT_A_ID, VARIANT_B_ID, EXTRA_VARIANT_ID];

pub(super) async fn compare(
    database: &TestDatabase,
    port: &PostgresIndexQueryPort,
    query: &IndexQuery,
    visible: &[Uuid],
    prices: &StorefrontVariantBasePriceSnapshot,
) -> TestResult<()> {
    // Use the native Inventory storage and reader. Only these stock quantities
    // and the test location allowlists are fixtures; no mock supplies eligibility.
    let migration = rustok_inventory::migrations::migrations()
        .into_iter()
        .find(|step| step.name() == "m20250130_000016_create_commerce_inventory")
        .ok_or("missing Inventory storage migration")?;
    migration
        .up(&SchemaManager::new(&database.migration))
        .await?;
    let [a_item, b_item, extra_item, a_level, b_level, extra_level] =
        [722, 723, 724, 725, 726, 727].map(Uuid::from_u128);
    database.writer.execute_unprepared(&format!(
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
    let sku_candidates = [EXTRA_VARIANT_ID, VARIANT_B_ID];
    let quantities = |channel: &'static str| {
        load_available_inventory_by_variant_for_public_channel(
            &database.source,
            TENANT_ID,
            &VARIANTS,
            Some(channel),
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

    // Change only location visibility. The amount of stock and saved Price
    // rows do not change; current channel eligibility must be read anew.
    database.writer.execute_unprepared(&format!(
        r#"UPDATE stock_locations
           SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["{CHANNEL}"]}}}}'::jsonb
           WHERE tenant_id = '{TENANT_ID}' AND id = '{OTHER_LOCATION}'"#
    )).await?;
    let after = quantities(CHANNEL).await?;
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
    Ok(())
}

fn composed_query(
    original: &IndexQuery,
    visible: &[Uuid],
    candidates: &[Uuid],
    quantities: &std::collections::HashMap<Uuid, i32>,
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
    query.filter = Some(stored_price_scope(link.clone(), &eligible)?);
    restrict_to_direct_products(query, visible)
}
