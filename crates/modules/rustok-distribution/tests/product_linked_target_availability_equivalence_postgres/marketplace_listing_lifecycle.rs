//! Additional co-located Marketplace owner evidence within the real Product
//! public-command lifecycle. The Listing is retained commercial history;
//! current Product publication is a separate selected observation.
use super::*;
use rustok_api::{PortActor, PortContext, PortError, PortErrorKind};
use rustok_marketplace_listing::{
    BUYER_SELLER_MATCH_CLAIM, BuyerSellerCandidate, BuyerSellerMatchRequest,
    CreateMarketplaceListingInput, MarketplaceBuyerSellerMatchPort, MarketplaceBuyerSellerMatcher,
    MarketplaceListingCommandPort, MarketplaceListingEligibilityRequest,
    MarketplaceListingIdRequest, MarketplaceListingReadPort, MarketplaceListingService,
    MarketplaceListingStatus, ReviewMarketplaceListingInput, SuspendMarketplaceListingInput,
};
use rustok_marketplace_seller::MarketplaceSellerService;
use rustok_product_ports::{
    ProductCatalogReadPort, ProductVariantPublicationReadPort, ProductVariantPublicationRequest,
    ProductVariantPublicationSnapshot, StorefrontVariantProductProjectionRequest,
};
use std::sync::Arc;
use std::time::Duration;

const SELLER: Uuid = Uuid::from_u128(895);

pub(super) struct ListingLifecycle {
    db: DatabaseConnection,
    service: MarketplaceListingService,
    unbound: MarketplaceListingService,
    catalog: Arc<dyn ProductCatalogReadPort>,
    buyer: MarketplaceBuyerSellerMatcher,
    actor: Uuid,
    a: Uuid,
    extra: Uuid,
    b: Uuid,
    staged: Uuid,
    dormant: Uuid,
}

impl ListingLifecycle {
    pub(super) async fn setup(
        database: &TestDatabase,
        runtime: &rustok_product::ProductCatalogReadRuntime,
        events: TransactionalEventBus,
        actor: Uuid,
    ) -> TestResult<Self> {
        let db = &database.writer;
        let manager = SchemaManager::new(db);
        for migration in rustok_marketplace_seller::migrations::migrations()
            .into_iter()
            .chain(rustok_marketplace_listing::migrations::migrations())
        {
            migration.up(&manager).await?;
        }
        db.execute_unprepared(&format!(
            "INSERT INTO marketplace_sellers (id,tenant_id,handle,status,onboarding_status)
              VALUES ('{SELLER}','{TENANT_ID}','publication-seller','active','approved');
             INSERT INTO marketplace_seller_translations (id,tenant_id,seller_id,locale,display_name)
              VALUES ('{}','{TENANT_ID}','{SELLER}','en','Publication Seller');",
            Uuid::from_u128(896)
        )).await?;
        let seller = Arc::new(MarketplaceSellerService::new(
            database.query.clone(),
            events.clone(),
        ));
        let identity = runtime
            .variant_identity_read_port()
            .ok_or("selected Product identity missing")?;
        let publication = runtime
            .variant_publication_read_port()
            .ok_or("selected Product publication missing")?;
        let service = MarketplaceListingService::new(
            db.clone(),
            events.clone(),
            seller.clone(),
            Some(identity.clone()),
        )
        .with_product_publication_reader(Some(publication.clone()));
        let unbound = MarketplaceListingService::new(
            db.clone(),
            events.clone(),
            seller.clone(),
            Some(identity.clone()),
        );
        let buyer = MarketplaceBuyerSellerMatcher::new(db.clone(), seller.clone());
        let mut fixture = Self {
            db: db.clone(),
            service,
            unbound,
            catalog: runtime.read_port(),
            buyer,
            actor,
            a: Uuid::nil(),
            extra: Uuid::nil(),
            b: Uuid::nil(),
            staged: Uuid::nil(),
            dormant: Uuid::nil(),
        };
        fixture.a = fixture
            .create_and_approve(VARIANT_A_ID, "listing-a", "local")
            .await?;
        fixture.extra = fixture
            .create_and_approve(EXTRA_VARIANT_ID, "listing-extra", "local")
            .await?;
        fixture.b = fixture
            .create_and_approve(VARIANT_B_ID, "listing-b", "local")
            .await?;
        fixture.staged = fixture
            .create_and_approve(VARIANT_A_ID, "listing-staged", "staged")
            .await?;
        fixture.dormant = fixture
            .create_and_approve(VARIANT_A_ID, "listing-dormant", "dormant")
            .await?;
        fixture
            .service
            .publish_listing(fixture.ctx("publish-dormant"), id(fixture.dormant))
            .await?;
        fixture
            .service
            .suspend_listing(
                fixture.ctx("suspend-dormant"),
                SuspendMarketplaceListingInput {
                    listing_id: fixture.dormant,
                    reason: "seller pause".into(),
                },
            )
            .await?;

        // A consumer cannot silently enable publication from the identity
        // owner, even when that identity proves the exact existing SKU.
        let absent = fixture
            .unbound
            .publish_listing(fixture.ctx("absent-publish"), id(fixture.staged))
            .await
            .unwrap_err();
        assert_eq!(absent.kind, PortErrorKind::Unavailable);
        // Also exercise a malformed substitute owner against the real mounted
        // service and DB. A malformed false observation is still unverified.
        let invalid = MarketplaceListingService::new(
            db.clone(),
            events.clone(),
            seller.clone(),
            Some(identity.clone()),
        )
        .with_product_publication_reader(Some(Arc::new(ForeignPublication)));
        let malformed = invalid
            .publish_listing(fixture.ctx("foreign-proof"), id(fixture.staged))
            .await
            .unwrap_err();
        assert_eq!(malformed.kind, PortErrorKind::Unavailable);
        for (listing, key) in [
            (fixture.a, "publish-a"),
            (fixture.extra, "publish-extra"),
            (fixture.b, "publish-b"),
        ] {
            let result = fixture
                .service
                .publish_listing(fixture.ctx(key), id(listing))
                .await?;
            assert_eq!(result.status, MarketplaceListingStatus::Active);
        }
        // Two independent idempotency keys contend on one Draft listing.
        // Hold the row until both fresh provider preflights finish and both
        // commands wait for the Listing owner lock. Exactly one may publish.
        let race = fixture
            .create_and_approve(VARIANT_B_ID, "listing-race", "race")
            .await?;
        let first = MarketplaceListingService::new(
            database.writer.clone(),
            events.clone(),
            seller.clone(),
            Some(identity.clone()),
        )
        .with_product_publication_reader(Some(publication.clone()));
        let second = MarketplaceListingService::new(
            database.work.clone(),
            events.clone(),
            seller,
            Some(identity),
        )
        .with_product_publication_reader(Some(publication));
        let held = database.source.begin().await?;
        held.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM marketplace_listings WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
            [TENANT_ID.into(), race.into()],
        ))
        .await?
        .ok_or("missing race listing")?;
        let first_context = fixture.ctx("race-publish-1");
        let second_context = fixture.ctx("race-publish-2");
        let a = tokio::spawn(async move { first.publish_listing(first_context, id(race)).await });
        let b = tokio::spawn(async move { second.publish_listing(second_context, id(race)).await });
        let waited = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let row = database.control.query_one_raw(Statement::from_string(DbBackend::Postgres,
                    "SELECT count(*) AS count FROM pg_stat_activity WHERE datname=current_database()
                     AND wait_event_type='Lock' AND query ILIKE '%marketplace_listings%'
                     AND application_name LIKE 'idx_link_availability_%'")).await?.ok_or("missing wait count")?;
                if row.try_get::<i64>("","count")? >= 2 {
                    return Ok::<_, Box<dyn Error + Send + Sync>>(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await;
        held.rollback().await?;
        let a = a.await?;
        let b = b.await?;
        waited.map_err(|_| "both Listing transitions must wait for the owner row lock")??;
        assert_ne!(
            a.is_ok(),
            b.is_ok(),
            "exactly one fresh activation must win"
        );
        let error = if a.is_err() {
            a.unwrap_err()
        } else {
            b.unwrap_err()
        };
        assert_eq!(error.kind, PortErrorKind::Conflict);

        let unavailable = MarketplaceListingReadPort::list_eligibility(
            &fixture.unbound,
            fixture.ctx("unbound-read"),
            request(VARIANT_A_ID),
        )
        .await?;
        assert!(
            unavailable[0]
                .reason_codes
                .contains(&"master_product_unavailable".into())
        );
        let malformed = MarketplaceListingReadPort::list_eligibility(
            &invalid,
            fixture.ctx("invalid-read"),
            request(VARIANT_A_ID),
        )
        .await?;
        assert!(
            malformed[0]
                .reason_codes
                .contains(&"master_product_unavailable".into())
        );
        for variant in [VARIANT_A_ID, EXTRA_VARIANT_ID, VARIANT_B_ID] {
            fixture.assert_eligibility(variant, true, None).await?;
        }
        assert_eq!(
            fixture.buyer_variants().await?,
            vec![VARIANT_A_ID, EXTRA_VARIANT_ID, VARIANT_B_ID]
        );

        // Change only the Product-owned authored channel visibility in the
        // fixture; the top-level Listing status must not be rewritten.
        db.execute_unprepared(&format!(
            "UPDATE products SET metadata='{{\"channel_visibility\":{{\"allowed_channel_slugs\":[\"beta\"]}}}}'::jsonb WHERE id='{PRODUCT_A_ID}'"
        )).await?;
        fixture
            .assert_eligibility(VARIANT_A_ID, false, Some("master_product_not_published"))
            .await?;
        fixture.assert_eligibility(VARIANT_B_ID, true, None).await?;
        let denied = fixture
            .service
            .publish_listing(fixture.ctx("staged-publish"), id(fixture.staged))
            .await
            .unwrap_err();
        assert_eq!(denied.kind, PortErrorKind::Validation);
        db.execute_unprepared(&format!(
            "UPDATE products SET metadata='{{}}'::jsonb WHERE id='{PRODUCT_A_ID}'"
        ))
        .await?;
        fixture.assert_eligibility(VARIANT_A_ID, true, None).await?;
        Ok(fixture)
    }

    fn ctx(&self, key: &str) -> PortContext {
        PortContext::new(
            TENANT_ID.to_string(),
            PortActor::user(self.actor.to_string()),
            "en",
            "listing-lifecycle",
        )
        // Intentionally different incidental admin channel; the owner
        // observation must be bound to the saved Listing channel alpha.
        .with_channel("admin")
        .with_deadline(Duration::from_secs(10))
        .with_idempotency_key(key)
    }

    async fn create_and_approve(&self, variant: Uuid, key: &str, market: &str) -> TestResult<Uuid> {
        let listing = self
            .service
            .create_listing(self.ctx(key), input(variant, key, market))
            .await?;
        self.service
            .submit_listing_for_review(self.ctx(&format!("{key}-submit")), id(listing.id))
            .await?;
        self.service
            .review_listing(
                self.ctx(&format!("{key}-review")),
                ReviewMarketplaceListingInput {
                    listing_id: listing.id,
                    approved: true,
                    note: None,
                },
            )
            .await?;
        Ok(listing.id)
    }

    async fn assert_eligibility(
        &self,
        variant: Uuid,
        expected: bool,
        reason: Option<&str>,
    ) -> TestResult<()> {
        let rows = MarketplaceListingReadPort::list_eligibility(
            &self.service,
            self.ctx("eligibility"),
            request(variant),
        )
        .await?;
        assert_eq!(rows.len(), 1, "{variant}");
        assert_eq!(rows[0].eligible, expected, "{:?}", rows[0].reason_codes);
        assert_eq!(rows[0].listing.status, MarketplaceListingStatus::Active);
        if let Some(reason) = reason {
            assert!(
                rows[0].reason_codes.iter().any(|value| value == reason),
                "{:?}",
                rows[0].reason_codes
            );
        }
        Ok(())
    }

    // Buyer matching accepts a Product-admitted cohort, not arbitrary stale
    // SKU IDs. This is the existing non-serving composition; do not make
    // Listing replicate a full Product storefront projection.
    async fn buyer_variants(&self) -> TestResult<Vec<Uuid>> {
        let context = PortContext::new(
            TENANT_ID.to_string(),
            PortActor::service("listing-buyer-comparison"),
            "en",
            "listing-buyer-comparison",
        )
        .with_channel("alpha")
        .with_claim(BUYER_SELLER_MATCH_CLAIM)
        .with_deadline(Duration::from_secs(10));
        let mut candidates = Vec::new();
        for (product_id, variant_id) in [
            (PRODUCT_A_ID, VARIANT_A_ID),
            (PRODUCT_A_ID, EXTRA_VARIANT_ID),
            (PRODUCT_B_ID, VARIANT_B_ID),
        ] {
            let admitted = self
                .catalog
                .read_storefront_variant_product_projection(
                    context.clone(),
                    StorefrontVariantProductProjectionRequest {
                        variant_id,
                        locale: Some("en".into()),
                        fallback_locale: Some("en".into()),
                        public_channel_slug: Some("alpha".into()),
                    },
                )
                .await?;
            if let Some(product) = admitted {
                assert_eq!((product.tenant_id, product.id), (TENANT_ID, product_id));
                candidates.push(BuyerSellerCandidate {
                    product_id,
                    variant_id,
                });
            }
        }
        Ok(self
            .buyer
            .match_buyer_seller_offers(
                context,
                BuyerSellerMatchRequest {
                    seller_id: SELLER,
                    market_slug: "local".into(),
                    channel_slug: "alpha".into(),
                    candidates,
                },
            )
            .await?
            .iter()
            .map(|m| m.candidate.variant_id)
            .collect())
    }

    pub(super) async fn after_unpublish(&self) -> TestResult<()> {
        self.assert_eligibility(VARIANT_A_ID, false, Some("master_product_not_published"))
            .await?;
        self.assert_eligibility(
            EXTRA_VARIANT_ID,
            false,
            Some("master_product_not_published"),
        )
        .await?;
        self.assert_eligibility(VARIANT_B_ID, true, None).await?;
        assert_eq!(self.buyer_variants().await?, vec![VARIANT_B_ID]);
        let denied = self
            .service
            .publish_listing(self.ctx("staged-publish"), id(self.staged))
            .await
            .unwrap_err();
        assert_eq!(denied.kind, PortErrorKind::Validation);
        let denied = self
            .service
            .reactivate_listing(self.ctx("reactivate-dormant"), id(self.dormant))
            .await
            .unwrap_err();
        assert_eq!(denied.kind, PortErrorKind::Validation);
        let draft = self
            .service
            .create_listing(
                self.ctx("draft-withdrawn"),
                input(VARIANT_A_ID, "draft-withdrawn", "draft-withdrawn"),
            )
            .await?;
        assert_eq!(
            draft.status,
            MarketplaceListingStatus::Draft,
            "identity-only draft does not require publication"
        );
        // Old success is a receipt, not a fresh observation or a state mutation.
        assert_eq!(
            self.unbound
                .publish_listing(self.ctx("publish-a"), id(self.a))
                .await?
                .status,
            MarketplaceListingStatus::Active
        );
        Ok(())
    }

    pub(super) async fn after_sku_delete(&self) -> TestResult<()> {
        self.assert_eligibility(EXTRA_VARIANT_ID, false, Some("master_variant_missing"))
            .await?;
        self.assert_eligibility(VARIANT_A_ID, false, Some("master_product_not_published"))
            .await?;
        self.assert_eligibility(VARIANT_B_ID, true, None).await?;
        assert_eq!(self.buyer_variants().await?, vec![VARIANT_B_ID]);
        let replay = self
            .unbound
            .publish_listing(self.ctx("publish-extra"), id(self.extra))
            .await?;
        assert_eq!(replay.id, self.extra);
        Ok(())
    }

    pub(super) async fn after_product_delete(&self) -> TestResult<()> {
        self.assert_eligibility(VARIANT_A_ID, false, Some("master_variant_missing"))
            .await?;
        self.assert_eligibility(EXTRA_VARIANT_ID, false, Some("master_variant_missing"))
            .await?;
        self.assert_eligibility(VARIANT_B_ID, true, None).await?;
        assert_eq!(self.buyer_variants().await?, vec![VARIANT_B_ID]);
        let denied = self
            .service
            .publish_listing(self.ctx("staged-publish"), id(self.staged))
            .await
            .unwrap_err();
        assert_eq!(denied.kind, PortErrorKind::Validation);
        let denied = self
            .service
            .reactivate_listing(self.ctx("reactivate-dormant"), id(self.dormant))
            .await
            .unwrap_err();
        assert_eq!(denied.kind, PortErrorKind::Validation);
        let replay = self
            .unbound
            .create_listing(
                self.ctx("listing-a"),
                input(VARIANT_A_ID, "listing-a", "local"),
            )
            .await?;
        assert_eq!(replay.id, self.a);
        let denied = self
            .service
            .create_listing(
                self.ctx("new-missing"),
                input(VARIANT_A_ID, "new-missing", "new-market"),
            )
            .await
            .unwrap_err();
        assert_eq!(denied.kind, PortErrorKind::Validation);
        let count: i64 = self.db.query_one_raw(Statement::from_string(DbBackend::Postgres,
            "SELECT count(*) AS count FROM sys_events WHERE event_type='marketplace.listing.published'"
        )).await?.ok_or("missing Listing outbox count")?.try_get("", "count")?;
        assert_eq!(
            count, 5,
            "publication and replay must not manufacture Listing events"
        );
        Ok(())
    }
}

struct ForeignPublication;
#[async_trait::async_trait]
impl ProductVariantPublicationReadPort for ForeignPublication {
    async fn read_variant_publication(
        &self,
        _context: PortContext,
        request: ProductVariantPublicationRequest,
    ) -> Result<Option<ProductVariantPublicationSnapshot>, PortError> {
        Ok(Some(ProductVariantPublicationSnapshot {
            tenant_id: Uuid::from_u128(999),
            product_id: PRODUCT_A_ID,
            variant_id: request.variant_id,
            channel_slug: request.channel_slug,
            published_in_channel: false,
        }))
    }
}

fn request(variant: Uuid) -> MarketplaceListingEligibilityRequest {
    MarketplaceListingEligibilityRequest {
        master_variant_id: variant,
        market_slug: "local".into(),
        channel_slug: "alpha".into(),
    }
}

fn id(listing_id: Uuid) -> MarketplaceListingIdRequest {
    MarketplaceListingIdRequest { listing_id }
}

fn input(variant: Uuid, sku: &str, market: &str) -> CreateMarketplaceListingInput {
    CreateMarketplaceListingInput {
        seller_id: SELLER,
        master_variant_id: variant,
        seller_sku: sku.into(),
        market_slug: market.into(),
        channel_slug: "alpha".into(),
        pricing_reference: Some("price".into()),
        inventory_reference: Some("stock".into()),
        fulfillment_profile_slug: None,
        metadata: serde_json::json!({}),
    }
}
