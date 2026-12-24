use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use chrono::{Duration, Utc};
use rustok_api::{PortActor, PortContext, PortError};
use rustok_marketplace_allocation_ports::{
    ListMarketplaceAllocationsByOrderRequest, ListMarketplaceAllocationsBySellerRequest,
    MarketplaceAllocationListResponse, MarketplaceAllocationReadPort, MarketplaceAllocationStatus,
    MarketplaceOrderAllocationResponse, ReadMarketplaceAllocationByLineRequest,
};
use sea_orm::{ConnectOptions, Database, DatabaseConnection};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use crate::MarketplaceCommissionService;
use crate::dto::{
    AssessMarketplaceOrderCommissionsInput, CreateMarketplaceCommissionRuleVersionInput,
    MarketplaceCommissionRuleStatus,
};
use crate::error::MarketplaceCommissionError;

#[tokio::test]
async fn assessment_selects_listing_then_seller_rule_and_replays_before_provider_read() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    let seller_id = Uuid::new_v4();
    let listing_id = Uuid::new_v4();
    let other_listing_id = Uuid::new_v4();
    let allocations = vec![
        allocation(tenant_id, order_id, seller_id, listing_id, 10_000),
        allocation(tenant_id, order_id, seller_id, other_listing_id, 20_000),
    ];
    let provider = Arc::new(FakeAllocationReader::new(allocations));
    let service = MarketplaceCommissionService::new(db, provider.clone());
    let effective_from = Utc::now().fixed_offset() - Duration::hours(1);

    service
        .create_rule_version_with_receipt(
            tenant_id,
            actor_id,
            "global-rule-v1",
            rule_input(Uuid::new_v4(), None, None, 100, 0, effective_from),
        )
        .await
        .unwrap();
    service
        .create_rule_version_with_receipt(
            tenant_id,
            actor_id,
            "seller-rule-v1",
            rule_input(
                Uuid::new_v4(),
                Some(seller_id),
                None,
                500,
                0,
                effective_from,
            ),
        )
        .await
        .unwrap();
    service
        .create_rule_version_with_receipt(
            tenant_id,
            actor_id,
            "listing-rule-v1",
            rule_input(
                Uuid::new_v4(),
                Some(seller_id),
                Some(listing_id),
                1_000,
                0,
                effective_from,
            ),
        )
        .await
        .unwrap();

    let assessed_at = Utc::now().fixed_offset();
    let input = AssessMarketplaceOrderCommissionsInput {
        order_id,
        assessed_at,
    };
    let created = service
        .assess_order_with_receipt(
            port_context(tenant_id, actor_id, "assess-order"),
            tenant_id,
            actor_id,
            "assess-order",
            input.clone(),
        )
        .await
        .unwrap();
    assert_eq!(created.assessments.len(), 2);
    let listing_assessment = created
        .assessments
        .iter()
        .find(|item| item.listing_id == listing_id)
        .expect("listing assessment should exist");
    assert_eq!(listing_assessment.rate_bps, 1_000);
    assert_eq!(listing_assessment.commission_amount, 1_000);

    let seller_assessment = created
        .assessments
        .iter()
        .find(|item| item.listing_id == other_listing_id)
        .expect("seller assessment should exist");
    assert_eq!(seller_assessment.rate_bps, 500);
    assert_eq!(seller_assessment.commission_amount, 1_000);
    assert_eq!(created.commission_total_amount, 2_000);
    assert_eq!(created.seller_proceeds_total_amount, 28_000);
    assert_eq!(provider.read_count(), 1);

    let replayed = service
        .assess_order_with_receipt(
            port_context(tenant_id, actor_id, "assess-order"),
            tenant_id,
            actor_id,
            "assess-order",
            input,
        )
        .await
        .unwrap();
    assert_eq!(replayed, created);
    assert_eq!(
        provider.read_count(),
        1,
        "replay must precede provider reads"
    );

    let conflict = service
        .assess_order_with_receipt(
            port_context(tenant_id, actor_id, "assess-order"),
            tenant_id,
            actor_id,
            "assess-order",
            AssessMarketplaceOrderCommissionsInput {
                order_id,
                assessed_at: assessed_at + Duration::seconds(1),
            },
        )
        .await;
    assert!(matches!(
        conflict,
        Err(MarketplaceCommissionError::IdempotencyConflict)
    ));
    assert_eq!(provider.read_count(), 1);
}

#[tokio::test]
async fn rule_versions_are_immutable_and_latest_version_wins_ties() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    let seller_id = Uuid::new_v4();
    let listing_id = Uuid::new_v4();
    let provider = Arc::new(FakeAllocationReader::new(vec![allocation(
        tenant_id, order_id, seller_id, listing_id, 10_000,
    )]));
    let service = MarketplaceCommissionService::new(db, provider);
    let rule_key = Uuid::new_v4();
    let effective_from = Utc::now().fixed_offset() - Duration::hours(1);

    let version_one = service
        .create_rule_version_with_receipt(
            tenant_id,
            actor_id,
            "rule-version-one",
            rule_input(rule_key, Some(seller_id), None, 200, 0, effective_from),
        )
        .await
        .unwrap();
    let version_two = service
        .create_rule_version_with_receipt(
            tenant_id,
            actor_id,
            "rule-version-two",
            rule_input(rule_key, Some(seller_id), None, 300, 0, effective_from),
        )
        .await
        .unwrap();
    assert_eq!(version_one.version, 1);
    assert_eq!(version_two.version, 2);
    assert_ne!(version_one.id, version_two.id);

    let assessed = service
        .assess_order_with_receipt(
            port_context(tenant_id, actor_id, "assess-latest-rule"),
            tenant_id,
            actor_id,
            "assess-latest-rule",
            AssessMarketplaceOrderCommissionsInput {
                order_id,
                assessed_at: Utc::now().fixed_offset(),
            },
        )
        .await
        .unwrap();
    assert_eq!(assessed.assessments[0].rule_version, 2);
    assert_eq!(assessed.assessments[0].rate_bps, 300);
}

fn rule_input(
    rule_key: Uuid,
    seller_id: Option<Uuid>,
    listing_id: Option<Uuid>,
    rate_bps: i32,
    fixed_amount: i64,
    effective_from: chrono::DateTime<chrono::FixedOffset>,
) -> CreateMarketplaceCommissionRuleVersionInput {
    CreateMarketplaceCommissionRuleVersionInput {
        rule_key,
        seller_id,
        listing_id,
        rate_bps,
        fixed_amount,
        currency_code: (fixed_amount > 0).then(|| "usd".to_string()),
        priority: 0,
        effective_from,
        effective_until: None,
        status: MarketplaceCommissionRuleStatus::Active,
        metadata: serde_json::json!({}),
    }
}

fn allocation(
    tenant_id: Uuid,
    order_id: Uuid,
    seller_id: Uuid,
    listing_id: Uuid,
    total_amount: i64,
) -> MarketplaceOrderAllocationResponse {
    let now = Utc::now().fixed_offset();
    MarketplaceOrderAllocationResponse {
        id: Uuid::new_v4(),
        tenant_id,
        order_id,
        order_line_item_id: Uuid::new_v4(),
        seller_id,
        listing_id,
        master_product_id: Uuid::new_v4(),
        master_variant_id: Uuid::new_v4(),
        quantity: 1,
        currency_code: "USD".to_string(),
        unit_amount: total_amount,
        subtotal_amount: total_amount,
        discount_amount: 0,
        tax_amount: 0,
        total_amount,
        listing_terms_version: 1,
        pricing_reference: None,
        inventory_reference: None,
        fulfillment_profile_slug: None,
        status: MarketplaceAllocationStatus::Allocated,
        metadata: serde_json::json!({}),
        created_at: now,
        updated_at: now,
    }
}

fn port_context(tenant_id: Uuid, actor_id: Uuid, key: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        format!("commission-test-{}", Uuid::new_v4()),
    )
    .with_deadline(std::time::Duration::from_secs(5))
    .with_idempotency_key(key)
}

async fn setup_database() -> DatabaseConnection {
    let url = format!(
        "sqlite:file:marketplace_commission_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await.unwrap();
    let manager = SchemaManager::new(&db);
    for migration in crate::migrations::migrations() {
        migration.up(&manager).await.unwrap();
    }
    db
}

struct FakeAllocationReader {
    allocations: Vec<MarketplaceOrderAllocationResponse>,
    reads: AtomicUsize,
}

impl FakeAllocationReader {
    fn new(allocations: Vec<MarketplaceOrderAllocationResponse>) -> Self {
        Self {
            allocations,
            reads: AtomicUsize::new(0),
        }
    }

    fn read_count(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl MarketplaceAllocationReadPort for FakeAllocationReader {
    async fn read_allocation_by_line(
        &self,
        _context: PortContext,
        request: ReadMarketplaceAllocationByLineRequest,
    ) -> Result<MarketplaceOrderAllocationResponse, PortError> {
        self.allocations
            .iter()
            .find(|allocation| allocation.order_line_item_id == request.order_line_item_id)
            .cloned()
            .ok_or_else(|| PortError::not_found("test.not_found", "allocation not found"))
    }

    async fn list_allocations_by_order(
        &self,
        _context: PortContext,
        request: ListMarketplaceAllocationsByOrderRequest,
    ) -> Result<Vec<MarketplaceOrderAllocationResponse>, PortError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self
            .allocations
            .iter()
            .filter(|allocation| allocation.order_id == request.order_id)
            .cloned()
            .collect())
    }

    async fn list_allocations_by_seller(
        &self,
        _context: PortContext,
        request: ListMarketplaceAllocationsBySellerRequest,
    ) -> Result<MarketplaceAllocationListResponse, PortError> {
        let items = self
            .allocations
            .iter()
            .filter(|allocation| allocation.seller_id == request.seller_id)
            .cloned()
            .collect::<Vec<_>>();
        Ok(MarketplaceAllocationListResponse {
            total: items.len() as u64,
            items,
            page: request.page.max(1),
            per_page: request.per_page.max(1),
        })
    }
}

#[tokio::test]
async fn nil_uuid_inputs_are_rejected() {
    let db = setup_database().await;
    let allocation = Arc::new(FakeAllocationReader {
        allocations: Vec::new(),
        reads: AtomicUsize::new(0),
    });
    let service = MarketplaceCommissionService::new(db, allocation);
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();

    // Nil tenant or actor in create_rule_version_with_receipt
    let rule_input = CreateMarketplaceCommissionRuleVersionInput {
        rule_key: Uuid::new_v4(),
        seller_id: None,
        listing_id: None,
        rate_bps: 1000,
        fixed_amount: 0,
        currency_code: None,
        priority: 0,
        effective_from: Utc::now().fixed_offset(),
        effective_until: None,
        status: MarketplaceCommissionRuleStatus::Active,
        metadata: serde_json::json!({}),
    };
    assert!(
        service
            .create_rule_version_with_receipt(Uuid::nil(), actor_id, "key1", rule_input.clone())
            .await
            .is_err()
    );
    assert!(
        service
            .create_rule_version_with_receipt(tenant_id, Uuid::nil(), "key2", rule_input.clone())
            .await
            .is_err()
    );

    // Nil rule_key
    let mut bad_rule = rule_input.clone();
    bad_rule.rule_key = Uuid::nil();
    assert!(
        service
            .create_rule_version_with_receipt(tenant_id, actor_id, "key3", bad_rule)
            .await
            .is_err()
    );

    // Nil tenant or order_id in assess_order_with_receipt
    let ctx = port_context(tenant_id, actor_id, "assess-nil");
    let assess_input = AssessMarketplaceOrderCommissionsInput {
        order_id: Uuid::new_v4(),
        assessed_at: Utc::now().fixed_offset(),
    };
    assert!(
        service
            .assess_order_with_receipt(
                ctx.clone(),
                Uuid::nil(),
                actor_id,
                "k4",
                assess_input.clone()
            )
            .await
            .is_err()
    );
    let mut bad_assess = assess_input.clone();
    bad_assess.order_id = Uuid::nil();
    assert!(
        service
            .assess_order_with_receipt(ctx.clone(), tenant_id, actor_id, "k5", bad_assess)
            .await
            .is_err()
    );

    // Read methods reject nil UUIDs
    assert!(
        service
            .get_assessment_by_allocation(Uuid::nil(), Uuid::new_v4())
            .await
            .is_err()
    );
    assert!(
        service
            .get_assessment_by_allocation(tenant_id, Uuid::nil())
            .await
            .is_err()
    );
    assert!(
        service
            .list_assessments_by_order(Uuid::nil(), Uuid::new_v4())
            .await
            .is_err()
    );
    assert!(
        service
            .list_assessments_by_order(tenant_id, Uuid::nil())
            .await
            .is_err()
    );
    assert!(
        service
            .list_assessments_by_seller(
                Uuid::nil(),
                crate::dto::ListMarketplaceCommissionAssessmentsBySellerRequest {
                    seller_id: Uuid::new_v4(),
                    page: 1,
                    per_page: 10,
                    status: None,
                }
            )
            .await
            .is_err()
    );
    assert!(
        service
            .list_assessments_by_seller(
                tenant_id,
                crate::dto::ListMarketplaceCommissionAssessmentsBySellerRequest {
                    seller_id: Uuid::nil(),
                    page: 1,
                    per_page: 10,
                    status: None,
                }
            )
            .await
            .is_err()
    );
    assert!(
        service
            .list_rules(
                Uuid::nil(),
                crate::dto::ListMarketplaceCommissionRulesRequest {
                    rule_key: None,
                    seller_id: None,
                    listing_id: None,
                    status: None,
                    page: 1,
                    per_page: 10,
                }
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn substituted_allocation_batches_fail_before_receipt_and_can_retry() {
    let db = setup_database().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let order = Uuid::new_v4();
    let good = allocation(tenant, order, Uuid::new_v4(), Uuid::new_v4(), 1_000);
    let service = MarketplaceCommissionService::new(
        db.clone(),
        Arc::new(FakeAllocationReader::new(vec![good.clone()])),
    );
    service
        .create_rule_version_with_receipt(
            tenant,
            actor,
            "rule",
            rule_input(
                Uuid::new_v4(),
                None,
                None,
                100,
                0,
                Utc::now().fixed_offset() - Duration::hours(1),
            ),
        )
        .await
        .unwrap();
    let input = AssessMarketplaceOrderCommissionsInput {
        order_id: order,
        assessed_at: Utc::now().fixed_offset(),
    };
    let mut duplicate_line = good.clone();
    duplicate_line.id = Uuid::new_v4();
    let mut foreign_currency = good.clone();
    foreign_currency.id = Uuid::new_v4();
    foreign_currency.order_line_item_id = Uuid::new_v4();
    foreign_currency.currency_code = "EUR".into();
    for bad in [
        vec![MarketplaceOrderAllocationResponse {
            tenant_id: Uuid::new_v4(),
            ..good.clone()
        }],
        vec![MarketplaceOrderAllocationResponse {
            seller_id: Uuid::nil(),
            ..good.clone()
        }],
        vec![MarketplaceOrderAllocationResponse {
            total_amount: 2_000,
            ..good.clone()
        }],
        vec![MarketplaceOrderAllocationResponse {
            unit_amount: i64::MAX,
            quantity: 2,
            ..good.clone()
        }],
        vec![good.clone(), duplicate_line],
        vec![good.clone(), foreign_currency],
    ] {
        let selected =
            MarketplaceCommissionService::new(db.clone(), Arc::new(FakeAllocationReader::new(bad)));
        assert!(matches!(
            selected
                .assess_order_with_receipt(
                    port_context(tenant, actor, "selected-assess"),
                    tenant,
                    actor,
                    "selected-assess",
                    input.clone()
                )
                .await,
            Err(MarketplaceCommissionError::Validation(_))
        ));
        assert!(
            selected
                .list_assessments_by_order(tenant, order)
                .await
                .unwrap()
                .is_empty()
        );
    }
    let assessed = service
        .assess_order_with_receipt(
            port_context(tenant, actor, "selected-assess"),
            tenant,
            actor,
            "selected-assess",
            input,
        )
        .await
        .unwrap();
    assert_eq!(assessed.assessments.len(), 1);
}

#[tokio::test]
#[ignore = "requires explicit disposable PostgreSQL in RUSTOK_COMMISSION_TEST_DATABASE_URL"]
async fn postgres_selected_commission_ports_replay_one_assessment_batch()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rustok_marketplace_commission_ports::{
        ListMarketplaceCommissionAssessmentsByOrderRequest, validate_commission_assessment_response,
    };
    use sea_orm::{ConnectionTrait, EntityTrait, PaginatorTrait};
    let url = std::env::var("RUSTOK_COMMISSION_TEST_DATABASE_URL")?;
    assert!(url.starts_with("postgres://") || url.starts_with("postgresql://"));
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let first = Database::connect(options.clone()).await?;
    let second = Database::connect(options).await?;
    let schema = format!("commission_ports_{}", Uuid::new_v4().simple());
    first
        .execute_unprepared(&format!(
            "CREATE SCHEMA \"{schema}\"; SET search_path TO \"{schema}\""
        ))
        .await?;
    second
        .execute_unprepared(&format!("SET search_path TO \"{schema}\""))
        .await?;
    let result: Result<(), Box<dyn std::error::Error + Send + Sync>> = async {
        let manager = SchemaManager::new(&first);
        for migration in crate::migrations::migrations() {
            migration.up(&manager).await?;
        }
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let order = Uuid::new_v4();
        let provider = Arc::new(FakeAllocationReader::new(vec![
            allocation(tenant, order, Uuid::new_v4(), Uuid::new_v4(), 10_000),
            allocation(tenant, order, Uuid::new_v4(), Uuid::new_v4(), 20_000),
        ]));
        let a = crate::in_process_marketplace_commission_runtime(first.clone(), provider.clone());
        let b = crate::in_process_marketplace_commission_runtime(second.clone(), provider.clone());
        let now = Utc::now().fixed_offset();
        a.command_port()
            .create_rule_version(
                port_context(tenant, actor, "rule"),
                rule_input(
                    Uuid::new_v4(),
                    None,
                    None,
                    1_000,
                    0,
                    now - Duration::hours(1),
                ),
            )
            .await?;
        let request = AssessMarketplaceOrderCommissionsInput {
            order_id: order,
            assessed_at: now,
        };
        let a_write = a.command_port();
        let b_write = b.command_port();
        let (left, right) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(
                a_write.assess_order(
                    port_context(tenant, actor, "shared-assess"),
                    request.clone()
                ),
                b_write.assess_order(
                    port_context(tenant, actor, "shared-assess"),
                    request.clone()
                ),
            )
        })
        .await?;
        let left = left?;
        let right = right?;
        assert_eq!(left, right);
        let totals = validate_commission_assessment_response(tenant, order, &left)?;
        assert_eq!(totals.commission_total_amount, 3_000);
        let count_before = provider.read_count();
        assert_eq!(
            b_write
                .assess_order(
                    port_context(tenant, actor, "shared-assess"),
                    request.clone()
                )
                .await?,
            left
        );
        assert_eq!(provider.read_count(), count_before);
        let rows = b
            .read_port()
            .list_assessments_by_order(
                port_context(tenant, actor, "read"),
                ListMarketplaceCommissionAssessmentsByOrderRequest { order_id: order },
            )
            .await?;
        assert_eq!(rows.len(), 2);
        let foreign = b
            .read_port()
            .list_assessments_by_order(
                port_context(Uuid::new_v4(), actor, "foreign"),
                ListMarketplaceCommissionAssessmentsByOrderRequest { order_id: order },
            )
            .await?;
        assert!(foreign.is_empty());
        assert!(
            b_write
                .assess_order(port_context(tenant, actor, "different"), request)
                .await
                .is_err()
        );
        assert_eq!(
            crate::entities::assessment::Entity::find()
                .count(&first)
                .await?,
            2
        );
        Ok(())
    }
    .await;
    second.close().await?;
    let cleanup = first
        .execute_unprepared(&format!("DROP SCHEMA \"{schema}\" CASCADE"))
        .await;
    result?;
    cleanup?;
    Ok(())
}
