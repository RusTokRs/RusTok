//! Reuse the embedded price/stock scenario with a real Marketplace seller match.
use rustok_marketplace_listing::{
    BUYER_SELLER_MATCH_CLAIM, BuyerSellerCandidate, BuyerSellerMatchRequest,
    MarketplaceBuyerSellerMatchPort, MarketplaceBuyerSellerMatcher,
};
use rustok_marketplace_seller::MarketplaceSellerService;

use super::*;

pub(in super::super) const SELLER: Uuid = Uuid::from_u128(730);
pub(in super::super) const OTHER_SELLER: Uuid = Uuid::from_u128(731);
pub(in super::super) const LISTING_A: Uuid = Uuid::from_u128(732);
pub(in super::super) const LISTING_B: Uuid = Uuid::from_u128(733);
pub(in super::super) const OTHER_LISTING: Uuid = Uuid::from_u128(734);
pub(in super::super) const MARKET: &str = "local";

pub(in super::super) async fn seed_offers(db: &DatabaseConnection) -> TestResult<()> {
    let manager = SchemaManager::new(db);
    for migration in rustok_marketplace_seller::migrations::migrations()
        .into_iter()
        .chain(rustok_marketplace_listing::migrations::migrations())
    {
        migration.up(&manager).await?;
    }
    db.execute_unprepared(&format!(
        "INSERT INTO marketplace_sellers (id, tenant_id, handle, status, onboarding_status) VALUES
             ('{SELLER}', '{TENANT_ID}', 'selected', 'active', 'approved'),
             ('{OTHER_SELLER}', '{TENANT_ID}', 'competitor', 'active', 'approved');
         INSERT INTO marketplace_listings
             (id, tenant_id, seller_id, master_product_id, master_variant_id, seller_sku,
              market_slug, channel_slug, status, approval_status, current_terms_version, published_at) VALUES
             ('{LISTING_A}', '{TENANT_ID}', '{SELLER}', '{PRODUCT_A_ID}', '{VARIANT_A_ID}', 'a',
              '{MARKET}', '{CHANNEL}', 'active', 'approved', 1, now()),
             ('{LISTING_B}', '{TENANT_ID}', '{SELLER}', '{PRODUCT_B_ID}', '{VARIANT_B_ID}', 'b',
              '{MARKET}', '{CHANNEL}', 'active', 'approved', 1, now()),
             ('{OTHER_LISTING}', '{TENANT_ID}', '{OTHER_SELLER}', '{PRODUCT_A_ID}', '{EXTRA_VARIANT_ID}', 'cheap',
              '{MARKET}', '{CHANNEL}', 'active', 'approved', 1, now());
         INSERT INTO marketplace_listing_terms (id, tenant_id, listing_id, version, pricing_reference, inventory_reference)
         SELECT id, tenant_id, id, 1, 'price-reference', 'stock-reference' FROM marketplace_listings;"
    )).await?;
    Ok(())
}

pub(super) async fn compare(
    database: &TestDatabase,
    port: &PostgresIndexQueryPort,
    query: &IndexQuery,
    visible: &[Uuid],
    category: &[Uuid],
    quantities: &std::collections::HashMap<Uuid, i32>,
) -> TestResult<()> {
    seed_offers(&database.writer).await?;
    let matcher = MarketplaceBuyerSellerMatcher::new(
        database.source.clone(),
        Arc::new(MarketplaceSellerService::new(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        )),
    );
    let context = PortContext::new(
        TENANT_ID.to_string(),
        PortActor::service("m8-buyer-catalog"),
        "en",
        "m8-buyer-seller",
    )
    .with_claim(BUYER_SELLER_MATCH_CLAIM)
    .with_channel(CHANNEL)
    .with_deadline(Duration::from_secs(10));
    let seller_matches = |roots: &[Uuid]| {
        let candidates = [
            (PRODUCT_A_ID, VARIANT_A_ID),
            (PRODUCT_B_ID, VARIANT_B_ID),
            (PRODUCT_A_ID, EXTRA_VARIANT_ID),
        ]
        .into_iter()
        .filter(|(product_id, _)| roots.contains(product_id))
        .map(|(product_id, variant_id)| BuyerSellerCandidate {
            product_id,
            variant_id,
        })
        .collect();
        matcher.match_buyer_seller_offers(
            context.clone(),
            BuyerSellerMatchRequest {
                seller_id: SELLER,
                market_slug: MARKET.into(),
                channel_slug: CHANNEL.into(),
                candidates,
            },
        )
    };
    let variants = |matches: Vec<rustok_marketplace_listing::BuyerSellerOfferMatch>| {
        matches
            .into_iter()
            .map(|offer| offer.candidate.variant_id)
            .collect::<Vec<_>>()
    };

    // The cheap stocked sibling ($1) only belongs to the other seller. The
    // selected seller's in-stock A starts at $22.50, behind B at $15.25.
    let selected = variants(seller_matches(visible).await?);
    assert_eq!(selected, [VARIANT_A_ID, VARIANT_B_ID]);
    assert_pages(
        port,
        composed_query(query, visible, &selected, quantities)?,
        &[
            (Decimal::new(1525, 2), PRODUCT_B_ID),
            (Decimal::new(2250, 2), PRODUCT_A_ID),
        ],
    )
    .await?;
    // A's selected SKU is too expensive even though the rival SKU on the
    // same Product has stock and a lower price in the same channel.
    let capped = port
        .execute_query(super::composed_query_with_ceiling(
            query,
            visible,
            &selected,
            quantities,
            Some(Decimal::new(1525, 2)),
        )?)
        .await?;
    assert!(!capped.has_more && capped.next_cursor.is_none());
    assert_ids_ordered(capped, &[PRODUCT_B_ID], 1);
    let category_matches = variants(seller_matches(category).await?);
    assert_eq!(category_matches, [VARIANT_A_ID]);
    let page = port
        .execute_query(composed_query(
            query,
            category,
            &category_matches,
            quantities,
        )?)
        .await?;
    assert!(!page.has_more && page.next_cursor.is_none());
    assert_ids_ordered(page, &[PRODUCT_A_ID], 1);

    // Withdraw the selected A listing. Neither the still-stocked cheap
    // competing SKU nor unchanged Price records can preserve A's membership.
    database
        .writer
        .execute_unprepared(&format!(
            "UPDATE marketplace_listings SET status = 'suspended' WHERE id = '{LISTING_A}'"
        ))
        .await?;
    let selected = variants(seller_matches(visible).await?);
    assert_eq!(selected, [VARIANT_B_ID]);
    let page = port
        .execute_query(composed_query(query, visible, &selected, quantities)?)
        .await?;
    assert!(!page.has_more && page.next_cursor.is_none());
    assert_ids_ordered(page, &[PRODUCT_B_ID], 1);
    Ok(())
}
