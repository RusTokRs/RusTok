use std::{sync::Arc, time::Duration};

use rustok_api::{PortActor, PortContext, PortErrorKind};
use rustok_core::events::{MemoryTransport, TransactionalEventBus};
use rustok_marketplace_seller::MarketplaceSellerService;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use crate::{
    BUYER_SELLER_MATCH_CLAIM, BuyerSellerCandidate, BuyerSellerMatchRequest, BuyerSellerOfferMatch,
    MAX_BUYER_SELLER_CANDIDATES, MarketplaceBuyerSellerMatchPort, MarketplaceBuyerSellerMatcher,
};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;
const TENANT: Uuid = Uuid::from_u128(1);
const OTHER_TENANT: Uuid = Uuid::from_u128(2);
const SELLER: Uuid = Uuid::from_u128(3);
const OTHER_SELLER: Uuid = Uuid::from_u128(4);
const PRODUCT: Uuid = Uuid::from_u128(5);
const FIRST: Uuid = Uuid::from_u128(6);
const SECOND: Uuid = Uuid::from_u128(7);
const OTHER: Uuid = Uuid::from_u128(8);
const LISTING_A: Uuid = Uuid::from_u128(9);
const LISTING_B: Uuid = Uuid::from_u128(10);
const LISTING_C: Uuid = Uuid::from_u128(11);
const LISTING_D: Uuid = Uuid::from_u128(12);
const LISTING_E: Uuid = Uuid::from_u128(13);
const LISTING_F: Uuid = Uuid::from_u128(14);

#[tokio::test]
#[ignore = "requires explicit disposable PostgreSQL in RUSTOK_INDEX_TEST_DATABASE_URL"]
async fn postgres_buyer_match_keeps_seller_scope_and_current_terms_separate_from_admin_reads()
-> TestResult {
    let url = std::env::var("RUSTOK_INDEX_TEST_DATABASE_URL")?;
    assert!(url.starts_with("postgres://") || url.starts_with("postgresql://"));
    let mut opts = ConnectOptions::new(url);
    opts.max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(opts).await?;
    let schema = format!("m8_buyer_seller_{}", Uuid::new_v4().simple());
    db.execute_unprepared(&format!(
        "CREATE SCHEMA \"{schema}\"; SET search_path TO \"{schema}\""
    ))
    .await?;
    let result = exercise(&db).await;
    let cleanup = db
        .execute_unprepared(&format!("DROP SCHEMA \"{schema}\" CASCADE"))
        .await;
    result?;
    cleanup?;
    Ok(())
}

async fn exercise(db: &DatabaseConnection) -> TestResult {
    let manager = SchemaManager::new(db);
    for migration in rustok_marketplace_seller::migrations::migrations()
        .into_iter()
        .chain(crate::migrations::migrations())
    {
        migration.up(&manager).await?;
    }
    db.execute_unprepared(&format!(
        "INSERT INTO marketplace_sellers (id, tenant_id, handle, status, onboarding_status) VALUES
            ('{SELLER}', '{TENANT}', 'selected', 'active', 'approved'),
            ('{OTHER_SELLER}', '{TENANT}', 'competitor', 'active', 'approved');
         INSERT INTO marketplace_listings
           (id, tenant_id, seller_id, master_product_id, master_variant_id, seller_sku,
            market_slug, channel_slug, status, approval_status, current_terms_version, published_at) VALUES
            ('{LISTING_A}', '{TENANT}', '{SELLER}', '{PRODUCT}', '{FIRST}', 'a', 'local', 'web', 'active', 'approved', 2, now()),
            ('{LISTING_B}', '{TENANT}', '{SELLER}', '{PRODUCT}', '{SECOND}', 'b', 'local', 'web', 'active', 'approved', 1, now()),
            ('{LISTING_C}', '{TENANT}', '{OTHER_SELLER}', '{PRODUCT}', '{OTHER}', 'c', 'local', 'web', 'active', 'approved', 1, now()),
            ('{LISTING_D}', '{TENANT}', '{SELLER}', '{PRODUCT}', '{OTHER}', 'd', 'local', 'mobile', 'active', 'approved', 1, now()),
            ('{LISTING_E}', '{OTHER_TENANT}', '{SELLER}', '{PRODUCT}', '{OTHER}', 'e', 'local', 'web', 'active', 'approved', 1, now()),
            ('{LISTING_F}', '{TENANT}', '{SELLER}', '{PRODUCT}', '{OTHER}', 'f', 'other', 'web', 'active', 'approved', 1, now());
         INSERT INTO marketplace_listing_terms (id, tenant_id, listing_id, version, pricing_reference, inventory_reference)
         SELECT id, tenant_id, id, 1, 'private-price', 'private-inventory' FROM marketplace_listings;
         INSERT INTO marketplace_listing_terms (id, tenant_id, listing_id, version, pricing_reference, inventory_reference)
         VALUES ('{}', '{TENANT}', '{LISTING_A}', 2, NULL, 'private-inventory');",
        Uuid::from_u128(15),
    )).await?;

    let events = TransactionalEventBus::new(Arc::new(MemoryTransport::new()));
    // The operational read does not need a seller translation or admin prose.
    let service = MarketplaceBuyerSellerMatcher::new(
        db.clone(),
        Arc::new(MarketplaceSellerService::new(db.clone(), events)),
    );
    let context = PortContext::new(
        TENANT.to_string(),
        PortActor::service("m8-buyer-catalog"),
        "en",
        "buyer-match",
    )
    .with_claim(BUYER_SELLER_MATCH_CLAIM)
    .with_channel("web")
    .with_deadline(Duration::from_secs(5));
    let [second, excluded, first] = [SECOND, OTHER, FIRST].map(|variant_id| BuyerSellerCandidate {
        product_id: PRODUCT,
        variant_id,
    });
    let request = BuyerSellerMatchRequest {
        seller_id: SELLER,
        market_slug: "local".into(),
        channel_slug: "web".into(),
        candidates: vec![second, excluded, first],
    };
    let read = || service.match_buyer_seller_offers(context.clone(), request.clone());
    let expected = |listing_id, candidate, terms_version| BuyerSellerOfferMatch {
        listing_id,
        seller_id: SELLER,
        candidate,
        terms_version,
    };

    let mut human = context.clone();
    human.actor = PortActor::user(TENANT.to_string());
    assert_eq!(
        service
            .match_buyer_seller_offers(human, request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let mut without_claim = context.clone();
    without_claim.claims.clear();
    assert_eq!(
        service
            .match_buyer_seller_offers(without_claim, request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let mut wrong_channel = request.clone();
    wrong_channel.channel_slug = "mobile".into();
    assert_eq!(
        service
            .match_buyer_seller_offers(context.clone(), wrong_channel)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    let mut duplicated = request.clone();
    duplicated.candidates.push(first);
    assert_eq!(
        service
            .match_buyer_seller_offers(context.clone(), duplicated)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    let mut oversized = request.clone();
    oversized.candidates = (1..=MAX_BUYER_SELLER_CANDIDATES + 1)
        .map(|n| BuyerSellerCandidate {
            product_id: PRODUCT,
            variant_id: Uuid::from_u128(n as u128),
        })
        .collect();
    assert_eq!(
        service
            .match_buyer_seller_offers(context.clone(), oversized)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    assert_eq!(read().await?, [expected(LISTING_B, second, 1)]);

    // Qualify A using only a newly published term version, not the old valid
    // term. Disabling approval, publication or lifecycle must each withhold B.
    let term = Uuid::from_u128(16);
    db.execute_unprepared(&format!(
        "INSERT INTO marketplace_listing_terms (id, tenant_id, listing_id, version, pricing_reference, inventory_reference)
         VALUES ('{term}', '{TENANT}', '{LISTING_A}', 3, 'current-price', 'current-stock');
         UPDATE marketplace_listings SET current_terms_version = 3 WHERE id = '{LISTING_A}';"
    )).await?;
    assert_eq!(
        read().await?,
        [
            expected(LISTING_B, second, 1),
            expected(LISTING_A, first, 3)
        ]
    );
    for (withdraw, restore) in [
        (
            "approval_status = 'rejected'",
            "approval_status = 'approved'",
        ),
        ("published_at = NULL", "published_at = now()"),
        ("status = 'suspended'", "status = 'active'"),
    ] {
        db.execute_unprepared(&format!(
            "UPDATE marketplace_listings SET {withdraw} WHERE id = '{LISTING_B}'"
        ))
        .await?;
        assert_eq!(read().await?, [expected(LISTING_A, first, 3)]);
        db.execute_unprepared(&format!(
            "UPDATE marketplace_listings SET {restore} WHERE id = '{LISTING_B}'"
        ))
        .await?;
    }

    db.execute_unprepared(&format!(
        "UPDATE marketplace_sellers SET status = 'suspended' WHERE id = '{SELLER}'"
    ))
    .await?;
    assert!(read().await?.is_empty());
    db.execute_unprepared(&format!(
        "UPDATE marketplace_sellers SET status = 'active' WHERE id = '{SELLER}'"
    ))
    .await?;

    let mut bad_product = request.clone();
    bad_product.candidates[0].product_id = OTHER;
    assert_eq!(
        service
            .match_buyer_seller_offers(context.clone(), bad_product)
            .await
            .unwrap_err()
            .code,
        "marketplace_listing.buyer_match_unverified"
    );
    db.execute_unprepared(&format!(
        "UPDATE marketplace_listings SET current_terms_version = 4 WHERE id = '{LISTING_A}'"
    ))
    .await?;
    assert_eq!(
        read().await.unwrap_err().code,
        "marketplace_listing.buyer_match_unverified"
    );
    db.execute_unprepared(&format!(
        "UPDATE marketplace_listings SET current_terms_version = 3 WHERE id = '{LISTING_A}'"
    ))
    .await?;
    db.execute_unprepared(&format!(
        "DELETE FROM marketplace_sellers WHERE id = '{SELLER}'"
    ))
    .await?;
    assert!(read().await?.is_empty());
    db.execute_unprepared(&format!(
        "INSERT INTO marketplace_sellers (id, tenant_id, handle, status, onboarding_status)
         VALUES ('{SELLER}', '{TENANT}', 'selected', 'active', 'approved')"
    ))
    .await?;
    db.execute_unprepared("ALTER TABLE marketplace_sellers RENAME TO unavailable_sellers")
        .await?;
    assert_eq!(
        read().await.unwrap_err().code,
        "marketplace_listing.buyer_match_seller_unavailable"
    );
    Ok(())
}
