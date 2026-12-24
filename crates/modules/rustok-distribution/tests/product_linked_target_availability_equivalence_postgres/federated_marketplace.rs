//! One offer lifecycle in the shared two-database M8 scenario.
use rustok_core::MigrationTrait;
use rustok_distribution::commerce_index::{CommerceIndexScope, verify_commerce_in_index_snapshot};
use rustok_distribution::inventory_index::{
    ChannelStockRefresh, ChannelStockRefreshError, publish_channel_stock_to_separate_store,
    read_verified_channel_stock_from_separate_store,
};
use rustok_distribution::marketplace_index::{
    BuyerOfferPublish, BuyerOfferPublishError, NativeMarketplaceBuyerOfferSourcePort,
    SeparateIndexBuyerSellerMatcher, publish_buyer_offers_to_separate_store,
};
use rustok_inventory::source_history::{
    InventoryBaselinePageRequest, InventorySourceHistory, StockLocationChannelVisibilityChange,
};
use rustok_marketplace_listing::{
    BUYER_SELLER_MATCH_CLAIM, BuyerSellerCandidate, BuyerSellerMatchRequest,
    MarketplaceBuyerSellerMatchPort, MarketplaceBuyerSellerMatcher,
    buyer_offer_source::in_process_marketplace_buyer_offer_source_port,
};
use rustok_marketplace_listing_ports::{
    BUYER_OFFER_PUBLISH_CLAIM, BuyerOfferObservation, BuyerOfferScope,
    MarketplaceBuyerOfferSourcePort,
};
use rustok_marketplace_seller::MarketplaceSellerService;
use rustok_marketplace_seller_ports::{
    MarketplaceSellerBuyerRevision, MarketplaceSellerBuyerRevisionPort, MarketplaceSellerStatus,
};
use rustok_outbox::{OutboxTransport, SysEventsMigration};
use sea_orm::TransactionTrait;

use super::{
    super::channel_stock_order::{ALPHA_LOCATION, seller_stock_order::*},
    *,
};

pub(super) async fn exercise_offer_publication(
    owner: &DatabaseConnection,
    index: &TestDatabase,
    storage: Uuid,
    owner_fixture: &PostgresDatabase,
    commerce: (
        &PostgresIndexQueryPort,
        &IndexQuery,
        &StorefrontVariantBasePriceSnapshot,
    ),
    (pricing, pricing_context): (&PricingService, &PortContext),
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
    // Compose the actual selected Seller owner at the comparison root.
    let seller_revision =
        rustok_marketplace_seller::in_process_marketplace_seller_buyer_revision_port();
    let listing_source = in_process_marketplace_buyer_offer_source_port(seller_revision.clone());
    let publish = |request| {
        publish_buyer_offers_to_separate_store(
            owner,
            &index.mutation,
            Some(listing_source.as_ref()),
            request,
        )
    };
    let absent =
        publish_buyer_offers_to_separate_store(owner, &index.mutation, None, request.clone()).await;
    assert!(
        matches!(absent, Err(BuyerOfferPublishError::Owner(error)) if error.code == "marketplace_listing.listing_source_capability_unavailable")
    );
    for bad in [
        SubstitutedSellerRevision::ForeignSeller,
        SubstitutedSellerRevision::Overflow,
    ] {
        let refused = publish_buyer_offers_to_separate_store(
            owner,
            &index.mutation,
            Some(in_process_marketplace_buyer_offer_source_port(Arc::new(bad)).as_ref()),
            request.clone(),
        )
        .await;
        assert!(
            matches!(refused, Err(BuyerOfferPublishError::Owner(error)) if error.code == "marketplace_seller.buyer_revision_unverified")
        );
    }
    let substituted = Arc::new(SubstitutedListingSource(listing_source.clone()));
    let refused = publish_buyer_offers_to_separate_store(
        owner,
        &index.mutation,
        Some(substituted.as_ref()),
        request.clone(),
    )
    .await;
    assert!(matches!(refused, Err(BuyerOfferPublishError::Owner(error))
        if error.code == "marketplace_listing.buyer_offer_observation_unverified"));
    let mut buyer_only = request.clone();
    buyer_only.context = context.clone();
    assert!(matches!(
        publish(buyer_only).await,
        Err(BuyerOfferPublishError::Owner(_))
    ));
    let mut foreign_tenant = request.clone();
    foreign_tenant.context.tenant_id = Uuid::new_v4().to_string();
    assert!(matches!(
        publish(foreign_tenant).await,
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
    let locker = owner_fixture.connect_single_session().await?;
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
    // A correct storage UUID is insufficient when the write tables would
    // resolve in a different schema on the selected Index connection.
    writer
        .execute_unprepared("CREATE TEMP TABLE index_inbox (wrong INTEGER)")
        .await?;
    assert!(matches!(
        publish(request.clone()).await,
        Err(BuyerOfferPublishError::Index)
    ));
    writer
        .execute_unprepared("DROP TABLE pg_temp.index_inbox")
        .await?;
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
    let (port, query, prices) = commerce;
    let indexed = SeparateIndexBuyerSellerMatcher::new(
        owner.clone(),
        index.query.clone(),
        storage,
        Some(listing_source.clone()),
    );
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
    let absent_reader =
        SeparateIndexBuyerSellerMatcher::new(owner.clone(), index.query.clone(), storage, None);
    assert_eq!(
        absent_reader
            .match_buyer_seller_offers(context.clone(), selection.clone())
            .await
            .unwrap_err()
            .code,
        "marketplace_listing.listing_source_capability_unavailable"
    );
    let wrong_reader = SeparateIndexBuyerSellerMatcher::new(
        owner.clone(),
        index.query.clone(),
        storage,
        Some(in_process_marketplace_buyer_offer_source_port(Arc::new(
            SubstitutedSellerRevision::ForeignSeller,
        ))),
    );
    assert_eq!(
        wrong_reader
            .match_buyer_seller_offers(context.clone(), selection.clone())
            .await
            .unwrap_err()
            .code,
        "marketplace_seller.buyer_revision_unverified"
    );
    let substituted_reader = SeparateIndexBuyerSellerMatcher::new(
        owner.clone(),
        index.query.clone(),
        storage,
        Some(substituted),
    );
    assert_eq!(
        substituted_reader
            .match_buyer_seller_offers(context.clone(), selection.clone())
            .await
            .unwrap_err()
            .code,
        "marketplace_listing.buyer_offer_observation_unverified"
    );
    for settings in [
        "SET TRANSACTION ISOLATION LEVEL READ COMMITTED",
        "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY",
    ] {
        let unsuitable = owner.begin().await?;
        unsuitable.execute_unprepared(settings).await?;
        assert_eq!(
            listing_source
                .lock_buyer_offer_candidates(&unsuitable, &context, &selection)
                .await
                .expect_err("owner contract must refuse a nonrepeatable or nonlockable snapshot")
                .code,
            "marketplace_listing.buyer_offer_snapshot_required"
        );
        unsuitable.rollback().await?;
    }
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
    let wrong_index = SeparateIndexBuyerSellerMatcher::new(
        owner.clone(),
        index.query.clone(),
        Uuid::new_v4(),
        Some(listing_source.clone()),
    );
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

    let history = InventorySourceHistory::new(
        rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
            rustok_product::in_process_product_variant_inventory_transaction_port(),
        ),
        owner.clone(),
    );
    let stock_events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(owner.clone())));
    let stock_context = PortContext::new(
        TENANT_ID.to_string(),
        PortActor::user(Uuid::from_u128(836).to_string()),
        "en",
        "m8-joint-commerce",
    )
    .with_claim(rustok_api::Permission::INVENTORY_MANAGE.to_string())
    .with_channel(CHANNEL)
    .with_deadline(Duration::from_secs(10))
    .with_idempotency_key("m8-joint-commerce");
    let stock_request = ChannelStockRefresh {
        context: stock_context.clone(),
        channel_id: prices.channel_id(),
        baseline_id: Uuid::from_u128(837),
        variants: VARIANTS.to_vec(),
        index_storage_id: storage,
    };
    let publish_stock =
        || publish_channel_stock_to_separate_store(owner, writer, stock_request.clone());
    let read_stock = || {
        read_verified_channel_stock_from_separate_store(owner, &index.query, stock_request.clone())
    };
    let route_stock = |from: &str, to: &str| {
        history.set_location_channel_visibility(
            &stock_context,
            &stock_events,
            StockLocationChannelVisibilityChange {
                location_id: ALPHA_LOCATION,
                expected_channels: vec![from.to_owned()],
                allowed_channels: vec![to.to_owned()],
            },
        )
    };
    let manager = SchemaManager::new(owner);
    let source_history = rustok_inventory::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261101_000027_create_inventory_source_history")
        .ok_or("missing Inventory source history migration")?;
    source_history.up(&manager).await?;
    SysEventsMigration.up(&manager).await?;
    assert!(
        !history
            .start_baseline(&stock_context, stock_request.baseline_id)
            .await?
            .active
    );
    let baseline = history
        .advance_baseline(
            &stock_context,
            &stock_events,
            InventoryBaselinePageRequest {
                baseline_id: stock_request.baseline_id,
                page_id: Uuid::from_u128(838),
                after_variant_id: None,
                limit: VARIANTS.len(),
            },
        )
        .await?;
    assert!(baseline.active);
    assert_eq!(baseline.record_count, VARIANTS.len() as u64);
    assert!(matches!(
        read_stock().await,
        Err(ChannelStockRefreshError::IndexNotCurrent)
    ));
    publish_stock().await?;

    // The test-only buyer query requires complete Inventory and Marketplace
    // observations before using the same-Variant price predicate in Index.
    // A rejection is never turned into a partial or empty result.
    let eligible_stock = || async {
        let stocks = read_stock().await?;
        let offers = read().await?;
        let mut eligible = HashMap::new();
        for row in stocks {
            let candidate = selection
                .candidates
                .iter()
                .find(|sku| sku.variant_id == row.variant_id)
                .ok_or("unexpected Inventory SKU")?;
            assert_eq!(candidate.product_id, row.product_id);
            let quantity = row.available.ok_or("live SKU reported as deleted")?;
            let matches = offers.iter().any(|offer| offer.candidate == *candidate);
            eligible.insert(row.variant_id, if matches { quantity } else { 0 });
        }
        assert_eq!(eligible.len(), selection.candidates.len());
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(eligible)
    };
    type Pause = (oneshot::Sender<()>, oneshot::Receiver<()>);
    let joined_page = async |query: IndexQuery,
                             prices: &StorefrontVariantBasePriceSnapshot,
                             pause: Option<Pause>|
           -> TestResult<IndexQueryPage> {
        let deadline = Instant::now() + Duration::from_secs(10);
        tokio::time::timeout_at(deadline.into(), async {
            let source = Arc::new(owner.begin().await?);
            source.execute_unprepared(
                "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ; SET LOCAL statement_timeout = '2s'",
            ).await?;
            let pinned = source.clone();
            let prices = prices.clone();
            let stock = stock_request.clone();
            let buyer = selection.clone();
            let buyer_context = context.clone();
            let listing_source = listing_source.clone();
            let result = port.execute_query_from_snapshot(deadline, move |target| {
                Box::pin(async move {
                    let eligible = verify_commerce_in_index_snapshot(
                        &pinned,
                        target,
                        CommerceIndexScope {
                            prices: &prices,
                            stock: &stock,
                            buyer: &buyer,
                            buyer_context: &buyer_context,
                            listing_source: Some(listing_source.as_ref()),
                        },
                    ).await.map_err(|error| DbErr::Custom(error.to_string()))?;
                    if let Some((admitted, resume)) = pause {
                        admitted.send(()).map_err(|_| DbErr::Custom("writer stopped".into()))?;
                        resume.await.map_err(|_| DbErr::Custom("writer did not resume".into()))?;
                    }
                    stock_query(&query, &eligible.into_iter().collect())
                        .map_err(|error| DbErr::Custom(error.to_string()))
                })
            }).await;
            // Keep the owner locks and check the original session through page/count.
            source.execute_unprepared("SELECT 1").await?;
            Arc::try_unwrap(source).map_err(|_| "owner snapshot still in use")?.rollback().await?;
            Ok(result?)
        }).await?
    };
    let agree = async |expected: &[(Uuid, i32)]| -> TestResult<()> {
        let current = buyer
            .match_buyer_seller_offers(context.clone(), selection.clone())
            .await?;
        let verified = read().await?;
        assert_eq!(verified, current);
        let eligible = eligible_stock().await?;
        let direct = load_available_inventory_by_variant_for_public_channel(
            owner,
            TENANT_ID,
            &VARIANTS,
            Some(CHANNEL),
            &rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
                rustok_product::in_process_product_variant_inventory_transaction_port(),
            ),
        )
        .await?;
        let mut native_eligible = direct;
        for (variant, quantity) in &mut native_eligible {
            if !current
                .iter()
                .any(|offer| offer.candidate.variant_id == *variant)
            {
                *quantity = 0;
            }
        }
        assert_eq!(eligible, native_eligible);
        let ordered = [
            (VARIANT_B_ID, Decimal::new(1525, 2), PRODUCT_B_ID),
            (VARIANT_A_ID, Decimal::new(2250, 2), PRODUCT_A_ID),
        ]
        .into_iter()
        .filter(|(variant, _, _)| native_eligible[variant] > 0)
        .map(|(_, amount, product)| (amount, product))
        .collect::<Vec<_>>();
        let mut next = query.clone();
        for index in 0..ordered.len().max(1) {
            let page = joined_page(next.clone(), prices, None).await?;
            let has_more = index + 1 < ordered.len();
            assert_eq!(page.has_more, has_more);
            assert_eq!(page.next_cursor.is_some(), has_more);
            if let Some(token) = &page.next_cursor {
                assert_eq!(
                    CursorCodec::decode_scoped_for_query(
                        token,
                        &stock_query(&next, &eligible)?,
                        port.registry(),
                    )?
                    .order_values,
                    [IndexValue::Decimal(ordered[index].0)]
                );
                next.pagination = Pagination::Cursor {
                    first: 1,
                    after: Some(token.clone()),
                };
            }
            let ids = ordered
                .get(index)
                .map(|(_, id)| *id)
                .into_iter()
                .collect::<Vec<_>>();
            assert_ids_ordered(page, &ids, ordered.len() as u64);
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
    assert!(
        read_stock()
            .await?
            .iter()
            .any(|row| { row.variant_id == EXTRA_VARIANT_ID && row.available == Some(4) })
    );
    agree(&[(LISTING_A, 1), (LISTING_B, 1)]).await?;

    // Retaining the delivery receipt does not make a changed target row
    // current. Neither duplicate publication nor the shadow read may succeed.
    writer
        .execute_unprepared(&format!(
            "UPDATE index_entities SET source_version = 3
             WHERE entity_name = 'buyer-offer' AND entity_id = '{LISTING_A}'"
        ))
        .await?;
    assert!(matches!(
        publish(request.clone()).await,
        Err(BuyerOfferPublishError::Index)
    ));
    assert_unverified().await;
    assert!(joined_page(query.clone(), prices, None).await.is_err());
    assert_eq!(inbox().await?, 2);
    writer
        .execute_unprepared(&format!(
            "UPDATE index_entities SET source_version = 2
             WHERE entity_name = 'buyer-offer' AND entity_id = '{LISTING_A}'"
        ))
        .await?;
    agree(&[(LISTING_A, 1), (LISTING_B, 1)]).await?;

    // A target update can land after the joined witness. The in-flight page
    // must still use the admitted snapshot; a fresh request must reject it.
    let stock_key = rustok_distribution::inventory_index::channel_stock_entity_id(
        VARIANT_A_ID,
        prices.channel_id(),
        CHANNEL,
    );
    let stock_payload = |quantity| {
        format!(
        "UPDATE index_entities SET payload = jsonb_set(payload, '{{available,value}}', '{quantity}')
         WHERE entity_id = '{stock_key}' AND entity_name = 'variant-channel-stock'",
    )
    };
    let (admitted, wait_admitted) = oneshot::channel();
    let (resume, wait_resume) = oneshot::channel();
    let during = joined_page(query.clone(), prices, Some((admitted, wait_resume)));
    let change = async {
        wait_admitted.await?;
        // Independent owner connection: a Pricing row used for this page must
        // still be held, not re-read from a potentially newer owner snapshot.
        let competitor = owner_fixture.connect_single_session().await?;
        let blocked = competitor
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                format!(
                    "SELECT revision FROM pricing_base_price_revisions
                 WHERE variant_id = '{VARIANT_A_ID}' FOR UPDATE NOWAIT"
                ),
            ))
            .await;
        competitor.close().await?;
        assert!(
            matches!(&blocked, Err(DbErr::Query(sea_orm::RuntimeErr::SqlxError(error)))
                if error.as_database_error().and_then(|d| d.code()).as_deref() == Some("55P03")),
            "{blocked:?}"
        );
        let changed = writer.execute_unprepared(&stock_payload(99)).await?;
        assert_eq!(changed.rows_affected(), 1);
        resume
            .send(())
            .map_err(|_| "snapshot reader did not resume")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    };
    let (during, change) = tokio::join!(during, change);
    change?;
    let during = during?;
    assert!(during.has_more && during.next_cursor.is_some());
    assert_ids_ordered(during, &[PRODUCT_B_ID], 2);
    assert!(joined_page(query.clone(), prices, None).await.is_err());
    writer.execute_unprepared(&stock_payload(2)).await?;
    agree(&[(LISTING_A, 1), (LISTING_B, 1)]).await?;

    // A changed stored payload with its old revision and receipt is not current.
    for version in [99, 1] {
        writer.execute_unprepared(&format!(
            "UPDATE index_entities SET payload = jsonb_set(payload, '{{terms_version,value}}', '{version}')
             WHERE entity_name = 'buyer-offer' AND entity_id = '{LISTING_A}'"
        )).await?;
        if version == 99 {
            assert_unverified().await;
            assert!(joined_page(query.clone(), prices, None).await.is_err());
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
    assert_eq!(route_stock(CHANNEL, "beta").await?.invalidated_variants, 2);
    let blocked = eligible_stock().await.expect_err("stale warehouse scope");
    assert!(matches!(
        blocked.downcast_ref::<ChannelStockRefreshError>(),
        Some(ChannelStockRefreshError::IndexNotCurrent)
    ));
    publish_stock().await?;
    // Inventory has caught up, but Marketplace is still stale.
    assert!(eligible_stock().await.is_err());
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
    // The selected B offer is current again, but its warehouse is still
    // hidden; the rival's stocked zero-price SKU must not make the count 1.
    assert!(
        eligible_stock()
            .await?
            .into_values()
            .all(|quantity| quantity == 0)
    );
    agree(&[(LISTING_B, 1)]).await?;
    assert_eq!(
        read_offers(index).await?,
        [(LISTING_A, 5, None), (LISTING_B, 4, Some(1))]
    );
    assert_eq!(route_stock("beta", CHANNEL).await?.invalidated_variants, 2);
    assert!(eligible_stock().await.is_err());
    publish_stock().await?;
    assert_eq!(eligible_stock().await?[&VARIANT_B_ID], 1);
    agree(&[(LISTING_B, 1)]).await?;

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
        publish(request.clone()).await?,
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
    // Restore verified inputs and then change all three owners during one
    // buyer read. The bounded comparison never exposes its provisional page.
    owner
        .execute_unprepared(&format!(
            "UPDATE marketplace_listings SET current_terms_version = 1 WHERE id = '{LISTING_B}';
             UPDATE marketplace_listings SET status = 'active' WHERE id = '{LISTING_A}'"
        ))
        .await?;
    publish(request.clone()).await?;
    agree(&[(LISTING_A, 2), (LISTING_B, 1)]).await?;
    let current_prices = || {
        pricing.read_storefront_variant_base_price_snapshot(
            pricing_context.clone(),
            vec![PRODUCT_A_ID, PRODUCT_B_ID],
            CURRENCY.to_owned(),
        )
    };
    let publish_prices = async |snapshot: &StorefrontVariantBasePriceSnapshot| {
        publish_base_price_index_scope_to_separate_store(
            owner,
            writer,
            storage,
            snapshot,
            Duration::from_secs(10),
        )
        .await
    };
    let (admitted, wait_admitted) = oneshot::channel();
    let (advanced, wait_advanced) = oneshot::channel();
    let read_during_change = async {
        guarded_commerce_page(owner, async {
            let eligible = eligible_stock().await?;
            let snapshot = current_prices().await?;
            let page = page_after_witness(
                port,
                stock_query(query, &eligible)?,
                &snapshot,
                async move {
                    admitted
                        .send(())
                        .map_err(|_| DbErr::Custom("writer did not start".into()))?;
                    wait_advanced
                        .await
                        .map_err(|_| DbErr::Custom("writer did not publish".into()))
                },
            )
            .await?;
            // PostgreSQL itself kept page, cursor and total together, but the
            // outer guard must not expose that provisional page after drift.
            assert!(page.has_more && page.next_cursor.is_some());
            assert_ids_ordered(page.clone(), &[PRODUCT_B_ID], 2);
            Ok(page)
        })
        .await
    };
    let write_during_read = async {
        wait_admitted.await?;
        let tx = owner.begin().await?;
        tx.execute_unprepared(&format!(
            "UPDATE prices SET amount = 900, amount_decimal = 9.00 WHERE variant_id = '{VARIANT_A_ID}';
             UPDATE marketplace_sellers SET status = 'suspended' WHERE id = '{SELLER}'"
        )).await?;
        tx.commit().await?;
        assert_eq!(route_stock(CHANNEL, "beta").await?.invalidated_variants, 2);
        let snapshot = current_prices().await?;
        publish_prices(&snapshot).await?;
        advanced.send(()).map_err(|_| "reader did not resume")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(snapshot)
    };
    let (read_result, write_result) = tokio::join!(read_during_change, write_during_read);
    let changed_prices = write_result?;
    assert!(
        matches!(
            read_result,
            Err(ref error) if matches!(error.downcast_ref::<DbErr>(),
                Some(DbErr::Custom(reason)) if reason == COMMERCE_CHANGED)
        ),
        "{read_result:?}"
    );

    // A fresh read also refuses once per missing projection, rather than
    // interpreting delay as no eligible products. Once all three are current,
    // zero results is legitimate. Then restore the warehouse and seller.
    let fresh_page = || {
        guarded_commerce_page(owner, async {
            let eligible = eligible_stock().await?;
            let snapshot = current_prices().await?;
            Ok(page(port, stock_query(query, &eligible)?, &snapshot).await?)
        })
    };
    let missing_stock = fresh_page().await.expect_err("only Price has caught up");
    assert!(matches!(
        missing_stock.downcast_ref::<ChannelStockRefreshError>(),
        Some(ChannelStockRefreshError::IndexNotCurrent)
    ));
    publish_stock().await?;
    let missing_offer = fresh_page()
        .await
        .expect_err("Marketplace has not caught up");
    assert!(
        matches!(missing_offer.downcast_ref::<rustok_api::PortError>(),
        Some(error) if error.code == "marketplace_listing.buyer_offer_index_unverified")
    );
    publish(request.clone()).await?;
    let empty = joined_page(query.clone(), &changed_prices, None).await?;
    assert!(!empty.has_more && empty.next_cursor.is_none());
    assert_ids_ordered(empty, &[], 0);
    owner
        .execute_unprepared(&format!(
            "UPDATE marketplace_sellers SET status = 'active' WHERE id = '{SELLER}'"
        ))
        .await?;
    route_stock("beta", CHANNEL).await?;
    publish_stock().await?;
    publish(request).await?;
    compare_pages(
        port,
        query,
        &changed_prices,
        &eligible_stock().await?,
        &[
            (Decimal::new(900, 2), PRODUCT_A_ID),
            (Decimal::new(1525, 2), PRODUCT_B_ID),
        ],
    )
    .await?;
    owner.execute_unprepared(&format!(
        "UPDATE prices SET amount = 2250, amount_decimal = 22.50 WHERE variant_id = '{VARIANT_A_ID}'"
    )).await?;
    publish_prices(&current_prices().await?).await?;

    #[allow(clippy::print_stdout)]
    {
        println!(
            "M8 separate Index Price, Inventory and Marketplace reject a mixed revision during page and count"
        );
    }
    Ok(())
}

const COMMERCE_CHANGED: &str = "commerce owners changed during the bounded comparison";

/// Test-only optimistic fence. One native owner query brackets the entire
/// operation, including the destination page/count. Every fixture identity is
/// explicit; monotonic owner revisions catch drift even if eligibility or the
/// amount later returns to the same value. This is not a distributed snapshot
/// or a serving fallback.
async fn guarded_commerce_page(
    owner: &DatabaseConnection,
    read: impl Future<Output = TestResult<IndexQueryPage>>,
) -> TestResult<IndexQueryPage> {
    tokio::time::timeout(Duration::from_secs(10), async {
        let before = commerce_revisions(owner).await?;
        let page = read.await?;
        if commerce_revisions(owner).await? != before {
            return Err(DbErr::Custom(COMMERCE_CHANGED.into()).into());
        }
        Ok(page)
    })
    .await?
}

async fn commerce_revisions(owner: &DatabaseConnection) -> TestResult<Vec<i64>> {
    let rows = owner
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT revision FROM (
            SELECT 1 AS family, variant_id AS id, revision
            FROM pricing_base_price_revisions WHERE variant_id = ANY($1::uuid[])
            UNION ALL
            SELECT 2, variant_id, source_version FROM inventory_source_records
            WHERE tenant_id = $2 AND variant_id = ANY($1::uuid[])
            UNION ALL
            SELECT 3, id, buyer_revision FROM marketplace_listings
            WHERE tenant_id = $2 AND id = ANY($3::uuid[])
            UNION ALL
            SELECT 4, id, buyer_revision FROM marketplace_sellers WHERE tenant_id = $2 AND id = $4
         ) pinned ORDER BY family, id",
            [
                VARIANTS.to_vec().into(),
                TENANT_ID.into(),
                vec![LISTING_A, LISTING_B].into(),
                SELLER.into(),
            ],
        ))
        .await?;
    assert_eq!(
        rows.len(),
        2 * VARIANTS.len() + 3,
        "incomplete owner revision vector"
    );
    Ok(rows
        .into_iter()
        .map(|row| row.try_get("", "revision"))
        .collect::<Result<_, _>>()?)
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

enum SubstitutedSellerRevision {
    ForeignSeller,
    Overflow,
}

#[async_trait::async_trait]
impl MarketplaceSellerBuyerRevisionPort<sea_orm::DatabaseTransaction>
    for SubstitutedSellerRevision
{
    async fn lock_buyer_seller_revision(
        &self,
        _: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        seller_id: Uuid,
    ) -> Result<MarketplaceSellerBuyerRevision, rustok_api::PortError> {
        Ok(MarketplaceSellerBuyerRevision {
            tenant_id,
            seller_id: match self {
                Self::ForeignSeller => Uuid::new_v4(),
                Self::Overflow => seller_id,
            },
            revision: match self {
                Self::ForeignSeller => 1,
                Self::Overflow => u64::MAX,
            },
            status: MarketplaceSellerStatus::Active,
        })
    }
}

struct SubstitutedListingSource(Arc<NativeMarketplaceBuyerOfferSourcePort>);

#[async_trait::async_trait]
impl MarketplaceBuyerOfferSourcePort<sea_orm::DatabaseTransaction> for SubstitutedListingSource {
    async fn lock_buyer_offers(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        context: &rustok_api::PortContext,
        scope: &BuyerOfferScope,
    ) -> Result<Vec<BuyerOfferObservation>, rustok_api::PortError> {
        let mut facts = self.0.lock_buyer_offers(tx, context, scope).await?;
        facts[0].tenant_id = Uuid::new_v4();
        Ok(facts)
    }

    async fn lock_buyer_offer_candidates(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        context: &rustok_api::PortContext,
        request: &BuyerSellerMatchRequest,
    ) -> Result<Vec<BuyerOfferObservation>, rustok_api::PortError> {
        let mut facts = self
            .0
            .lock_buyer_offer_candidates(tx, context, request)
            .await?;
        facts[0].product_id = Uuid::new_v4();
        Ok(facts)
    }
}
