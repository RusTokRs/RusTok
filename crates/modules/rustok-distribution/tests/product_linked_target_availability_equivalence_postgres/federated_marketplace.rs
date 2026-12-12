//! One offer lifecycle in the shared two-database M8 scenario.
use rustok_distribution::marketplace_index::{
    BuyerOfferPublish, BuyerOfferPublishError, SeparateIndexBuyerSellerMatcher,
    publish_buyer_offers_to_separate_store,
};
use rustok_marketplace_listing::{
    BUYER_SELLER_MATCH_CLAIM, BuyerSellerCandidate, BuyerSellerMatchRequest,
    MarketplaceBuyerSellerMatchPort, MarketplaceBuyerSellerMatcher,
    buyer_offer_source::{BUYER_OFFER_PUBLISH_CLAIM, BuyerOfferScope},
};
use rustok_marketplace_seller::MarketplaceSellerService;
use sea_orm::TransactionTrait;

use super::{super::channel_stock_order::seller_stock_order::*, *};

pub(super) async fn exercise_offer_publication(
    owner: &DatabaseConnection,
    index: &TestDatabase,
    storage: Uuid,
    owner_url: &str,
    commerce: (
        &PostgresIndexQueryPort,
        &IndexQuery,
        &StorefrontVariantBasePriceSnapshot,
        &HashMap<Uuid, i32>,
    ),
) -> TestResult<()> {
    seed_offers(owner).await?;
    assert!(
        !SchemaManager::new(&index.query)
            .has_table("marketplace_listings")
            .await?
    );
    assert!(
        !SchemaManager::new(&index.query)
            .has_table("marketplace_sellers")
            .await?
    );
    let context = PortContext::new(
        TENANT_ID.to_string(),
        PortActor::service("m8-marketplace-shadow"),
        "en",
        "m8-marketplace-shadow",
    )
    .with_claim(BUYER_SELLER_MATCH_CLAIM)
    .with_channel(CHANNEL)
    .with_deadline(Duration::from_secs(10));
    let request = BuyerOfferPublish {
        context: context.clone().with_claim(BUYER_OFFER_PUBLISH_CLAIM),
        scope: BuyerOfferScope {
            seller_id: SELLER,
            market_slug: MARKET.into(),
            listing_ids: vec![LISTING_B, LISTING_A],
        },
        index_storage_id: storage,
    };
    let publish = |request| publish_buyer_offers_to_separate_store(owner, &index.mutation, request);
    let mut buyer_only = request.clone();
    buyer_only.context = context.clone();
    assert!(matches!(
        publish(buyer_only).await,
        Err(BuyerOfferPublishError::Owner(_))
    ));
    let mut wrong_seller = request.clone();
    wrong_seller.scope.listing_ids.push(OTHER_LISTING);
    assert!(matches!(
        publish(wrong_seller).await,
        Err(BuyerOfferPublishError::Owner(_))
    ));
    let mut wrong_market = request.clone();
    wrong_market.scope.market_slug = "not-local".into();
    assert!(matches!(
        publish(wrong_market).await,
        Err(BuyerOfferPublishError::Owner(_))
    ));
    let mut wrong_channel = request.clone();
    wrong_channel.context = wrong_channel.context.with_channel("not-web");
    assert!(matches!(
        publish(wrong_channel).await,
        Err(BuyerOfferPublishError::Owner(_))
    ));
    let mut wrong_storage = request.clone();
    wrong_storage.index_storage_id = Uuid::new_v4();
    assert!(matches!(
        publish(wrong_storage).await,
        Err(BuyerOfferPublishError::Index)
    ));

    // The normal fixture pool has one connection. Use a second session
    // to contend for a row lock rather than exhausting the publisher pool.
    let locker = connect(owner_url).await?;
    let held = locker.begin().await?;
    assert!(
        held.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM marketplace_sellers WHERE id = $1 FOR UPDATE",
            [SELLER.into()],
        ))
        .await?
        .is_some()
    );
    let blocked = publish(request.clone()).await;
    held.rollback().await?;
    locker.close().await?;
    assert!(
        matches!(blocked, Err(BuyerOfferPublishError::Owner(_))),
        "{blocked:?}"
    );

    let writer = &index.mutation;
    writer
        .execute_unprepared(&format!(
            "ALTER TABLE index_entities ADD CONSTRAINT refuse_second_buyer_offer
         CHECK (entity_name <> 'buyer-offer' OR entity_id <> '{LISTING_B}')"
        ))
        .await?;
    assert!(matches!(
        publish(request.clone()).await,
        Err(BuyerOfferPublishError::Index)
    ));
    let inbox = async || -> TestResult<i64> {
        Ok(index.query.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT count(*) AS total FROM index_inbox WHERE source_name = 'marketplace-buyer-offer'",
        )).await?.ok_or("no Marketplace receipt count")?.try_get("", "total")?)
    };
    assert_eq!(inbox().await?, 0);
    assert!(read_offers(index).await?.is_empty());
    writer
        .execute_unprepared("ALTER TABLE index_entities DROP CONSTRAINT refuse_second_buyer_offer")
        .await?;

    let buyer = MarketplaceBuyerSellerMatcher::new(
        owner.clone(),
        Arc::new(MarketplaceSellerService::new(
            owner.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        )),
    );
    let (port, query, prices, stock) = commerce;
    let indexed = SeparateIndexBuyerSellerMatcher::new(owner.clone(), index.query.clone(), storage);
    let selection = BuyerSellerMatchRequest {
        seller_id: SELLER,
        market_slug: MARKET.into(),
        channel_slug: CHANNEL.into(),
        candidates: vec![
            BuyerSellerCandidate {
                product_id: PRODUCT_A_ID,
                variant_id: VARIANT_A_ID,
            },
            BuyerSellerCandidate {
                product_id: PRODUCT_B_ID,
                variant_id: VARIANT_B_ID,
            },
            BuyerSellerCandidate {
                product_id: PRODUCT_A_ID,
                variant_id: EXTRA_VARIANT_ID,
            },
        ],
    };
    let read = || indexed.match_buyer_seller_offers(context.clone(), selection.clone());
    let assert_unverified = || async {
        let error = read()
            .await
            .expect_err("must not turn stale data into a partial match");
        assert_eq!(
            error.code,
            "marketplace_listing.buyer_offer_index_unverified"
        );
    };
    assert_unverified().await;
    let wrong_index =
        SeparateIndexBuyerSellerMatcher::new(owner.clone(), index.query.clone(), Uuid::new_v4());
    assert!(
        wrong_index
            .match_buyer_seller_offers(context.clone(), selection.clone())
            .await
            .is_err()
    );
    let mut wrong_product = selection.clone();
    wrong_product.candidates[0].product_id = PRODUCT_B_ID;
    assert!(
        indexed
            .match_buyer_seller_offers(context.clone(), wrong_product)
            .await
            .is_err()
    );

    let agree = async |expected: &[(Uuid, i32)]| -> TestResult<()> {
        let current = buyer
            .match_buyer_seller_offers(context.clone(), selection.clone())
            .await?;
        let verified = read().await?;
        assert_eq!(verified, current);
        if !verified.is_empty() {
            let mut eligible = stock.clone();
            for (variant, quantity) in &mut eligible {
                if !verified
                    .iter()
                    .any(|offer| offer.candidate.variant_id == *variant)
                {
                    *quantity = 0;
                }
            }
            let ordered = [
                (LISTING_B, Decimal::new(1525, 2), PRODUCT_B_ID),
                (LISTING_A, Decimal::new(2250, 2), PRODUCT_A_ID),
            ]
            .into_iter()
            .filter(|(listing, _, _)| expected.iter().any(|(id, _)| id == listing))
            .map(|(_, amount, product)| (amount, product))
            .collect::<Vec<_>>();
            compare_pages(port, query, prices, &eligible, &ordered).await?;
        }
        assert_eq!(
            current
                .iter()
                .map(|row| (row.listing_id, row.terms_version))
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            read_offers(index)
                .await?
                .into_iter()
                .filter_map(|(id, _, terms)| terms.map(|version| (id, version)))
                .collect::<Vec<_>>(),
            expected
        );
        Ok(())
    };
    assert_eq!(
        publish(request.clone()).await?,
        vec![MutationApplyOutcome::Applied { source_version: 2 }; 2]
    );
    assert_eq!(
        publish(request.clone()).await?,
        vec![MutationApplyOutcome::Duplicate { source_version: 2 }; 2]
    );
    assert_eq!(inbox().await?, 2);
    agree(&[(LISTING_A, 1), (LISTING_B, 1)]).await?;

    // A changed stored payload with its old revision and receipt is not current.
    for version in [99, 1] {
        writer.execute_unprepared(&format!(
            "UPDATE index_entities SET payload = jsonb_set(payload, '{{terms_version,value}}', '{version}')
             WHERE entity_name = 'buyer-offer' AND entity_id = '{LISTING_A}'"
        )).await?;
        if version == 99 {
            assert_unverified().await;
        }
    }
    agree(&[(LISTING_A, 1), (LISTING_B, 1)]).await?;

    let discarded = owner.begin().await?;
    discarded
        .execute_unprepared(&format!(
            "UPDATE marketplace_sellers SET status = 'suspended' WHERE id = '{SELLER}'"
        ))
        .await?;
    discarded.rollback().await?;
    assert_eq!(
        publish(request.clone()).await?,
        vec![MutationApplyOutcome::Duplicate { source_version: 2 }; 2]
    );

    // Seller state alone changes both selected offers, not their terms.
    owner
        .execute_unprepared(&format!(
            "UPDATE marketplace_sellers SET status = 'suspended' WHERE id = '{SELLER}'"
        ))
        .await?;
    assert_unverified().await;
    publish(request.clone()).await?;
    agree(&[]).await?;
    assert_eq!(
        read_offers(index).await?,
        [(LISTING_A, 3, None), (LISTING_B, 3, None)]
    );

    // Reactivate the seller, but withdraw A while its new terms await approval.
    owner
        .execute_unprepared(&format!(
            "UPDATE marketplace_sellers SET status = 'active' WHERE id = '{SELLER}';
         INSERT INTO marketplace_listing_terms
           (id, tenant_id, listing_id, version, pricing_reference, inventory_reference)
         VALUES ('{}', '{TENANT_ID}', '{LISTING_A}', 2, 'new-price-reference', 'stock-reference');
         UPDATE marketplace_listings SET status = 'draft', approval_status = 'draft',
            current_terms_version = 2, published_at = NULL WHERE id = '{LISTING_A}';",
            Uuid::from_u128(835),
        ))
        .await?;
    assert_unverified().await;
    publish(request.clone()).await?;
    agree(&[(LISTING_B, 1)]).await?;
    assert_eq!(
        read_offers(index).await?,
        [(LISTING_A, 5, None), (LISTING_B, 4, Some(1))]
    );

    owner
        .execute_unprepared(&format!(
            "UPDATE marketplace_listings SET status = 'active', approval_status = 'approved',
         published_at = now() WHERE id = '{LISTING_A}'"
        ))
        .await?;
    assert_unverified().await;
    publish(request.clone()).await?;
    agree(&[(LISTING_A, 2), (LISTING_B, 1)]).await?;
    assert_eq!(
        read_offers(index).await?,
        [(LISTING_A, 6, Some(2)), (LISTING_B, 4, Some(1))]
    );

    owner
        .execute_unprepared(&format!(
            "UPDATE marketplace_listings SET status = 'archived' WHERE id = '{LISTING_A}'"
        ))
        .await?;
    assert_unverified().await;
    publish(request.clone()).await?;
    agree(&[(LISTING_B, 1)]).await?;
    assert_eq!(
        read_offers(index).await?,
        [(LISTING_A, 7, None), (LISTING_B, 4, Some(1))]
    );
    assert_eq!(
        publish(request).await?,
        vec![
            MutationApplyOutcome::Duplicate { source_version: 7 },
            MutationApplyOutcome::Duplicate { source_version: 4 },
        ]
    );
    assert_eq!(inbox().await?, 8);
    // Missing terms for this retained listing are broken owner data, not a
    // confirmed zero matches. Never run a page/count with a partial batch.
    owner
        .execute_unprepared(&format!(
            "UPDATE marketplace_listings SET current_terms_version = 3 WHERE id = '{LISTING_B}'"
        ))
        .await?;
    assert_eq!(
        read().await.expect_err("unverified owner").kind,
        rustok_api::PortErrorKind::InvariantViolation
    );
    #[allow(clippy::print_stdout)]
    {
        println!("M8 federated Marketplace offer freshness before sorting and counts verified");
    }
    Ok(())
}

async fn read_offers(index: &TestDatabase) -> TestResult<Vec<(Uuid, i64, Option<i32>)>> {
    index.query.query_all_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT entity_id, source_version::bigint AS version, is_deleted,
                (payload #>> '{terms_version,value}')::int AS terms_version, payload IS NULL AS empty,
                payload ?| array['pricing_reference', 'inventory_reference', 'metadata', 'seller_sku'] AS private
         FROM index_entities WHERE entity_name = 'buyer-offer' ORDER BY entity_id",
    )).await?.into_iter().map(|row| {
        let deleted: bool = row.try_get("", "is_deleted")?;
        assert_eq!(row.try_get::<bool>("", "empty")?, deleted);
        assert!(!row.try_get::<Option<bool>>("", "private")?.unwrap_or(false));
        let terms: Option<i32> = row.try_get("", "terms_version")?;
        assert_eq!(terms.is_none(), deleted);
        Ok((row.try_get("", "entity_id")?, row.try_get("", "version")?, terms))
    }).collect()
}
