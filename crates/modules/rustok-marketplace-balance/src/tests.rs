use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use chrono::{Duration, Utc};
use rustok_api::{PortActor, PortContext, PortError};
use rustok_marketplace_commission_ports::{
    ListMarketplaceCommissionAssessmentsByOrderRequest,
    ListMarketplaceCommissionAssessmentsBySellerRequest, ListMarketplaceCommissionRulesRequest,
    MarketplaceCommissionAssessmentListResponse, MarketplaceCommissionAssessmentResponse,
    MarketplaceCommissionAssessmentStatus, MarketplaceCommissionReadPort,
    MarketplaceCommissionRuleListResponse, ReadMarketplaceCommissionAssessmentRequest,
};
use sea_orm::{ConnectOptions, Database, DatabaseConnection, EntityTrait, PaginatorTrait};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use crate::MarketplaceLedgerService;
use crate::dto::{
    MarketplaceLedgerAccountCode, MarketplaceLedgerEntryDirection, PostMarketplaceOrderLedgerInput,
};
use crate::entities::{entry, receipt, transaction};
use crate::error::MarketplaceLedgerError;

#[tokio::test]
async fn order_posting_is_balanced_atomic_and_replay_safe() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    let seller_id = Uuid::new_v4();
    let provider = Arc::new(FakeCommissionReader::new(vec![
        assessment(tenant_id, order_id, seller_id, 10_000, 1_000),
        assessment(tenant_id, order_id, seller_id, 20_000, 2_000),
    ]));
    let service = MarketplaceLedgerService::new(db.clone(), provider.clone());
    let input = PostMarketplaceOrderLedgerInput {
        order_id,
        posted_at: Utc::now().fixed_offset(),
        expected_assessment_set_hash: None,
        expected_currency_code: None,
    };

    let posted = service
        .post_order_with_receipt(
            port_context(tenant_id, actor_id, "post-order"),
            tenant_id,
            actor_id,
            "post-order",
            input.clone(),
        )
        .await
        .unwrap();

    assert_eq!(posted.debit_total_amount, 30_000);
    assert_eq!(posted.credit_total_amount, 30_000);
    assert_eq!(posted.entries.len(), 6);
    assert_eq!(
        posted
            .entries
            .iter()
            .filter(|entry| {
                entry.account_code == MarketplaceLedgerAccountCode::MarketplaceClearing
                    && entry.direction == MarketplaceLedgerEntryDirection::Debit
            })
            .map(|entry| entry.amount)
            .sum::<i64>(),
        30_000
    );
    assert_eq!(
        posted
            .entries
            .iter()
            .filter(|entry| {
                entry.account_code == MarketplaceLedgerAccountCode::PlatformCommissionRevenue
                    && entry.direction == MarketplaceLedgerEntryDirection::Credit
            })
            .map(|entry| entry.amount)
            .sum::<i64>(),
        3_000
    );
    assert_eq!(
        posted
            .entries
            .iter()
            .filter(|entry| {
                entry.account_code == MarketplaceLedgerAccountCode::SellerPayable
                    && entry.direction == MarketplaceLedgerEntryDirection::Credit
            })
            .map(|entry| entry.amount)
            .sum::<i64>(),
        27_000
    );
    assert_eq!(provider.read_count(), 1);

    let replayed = service
        .post_order_with_receipt(
            port_context(tenant_id, actor_id, "post-order"),
            tenant_id,
            actor_id,
            "post-order",
            input.clone(),
        )
        .await
        .unwrap();
    assert_eq!(replayed, posted);
    assert_eq!(
        provider.read_count(),
        1,
        "receipt replay must precede provider reads"
    );

    let conflict = service
        .post_order_with_receipt(
            port_context(tenant_id, actor_id, "post-order"),
            tenant_id,
            actor_id,
            "post-order",
            PostMarketplaceOrderLedgerInput {
                order_id,
                posted_at: input.posted_at + Duration::seconds(1),
                expected_assessment_set_hash: None,
                expected_currency_code: None,
            },
        )
        .await;
    assert!(matches!(
        conflict,
        Err(MarketplaceLedgerError::IdempotencyConflict)
    ));
    assert_eq!(provider.read_count(), 1);

    let second_key = service
        .post_order_with_receipt(
            port_context(tenant_id, actor_id, "post-order-second-key"),
            tenant_id,
            actor_id,
            "post-order-second-key",
            input,
        )
        .await;
    assert!(matches!(
        second_key,
        Err(MarketplaceLedgerError::OrderAlreadyPosted(id)) if id == order_id
    ));
    assert_eq!(provider.read_count(), 2);
    assert_eq!(transaction::Entity::find().count(&db).await.unwrap(), 1);
    assert_eq!(entry::Entity::find().count(&db).await.unwrap(), 6);
    assert_eq!(receipt::Entity::find().count(&db).await.unwrap(), 1);
}

#[tokio::test]
async fn reversed_assessment_is_rejected_before_receipt_admission() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    let seller_id = Uuid::new_v4();
    let mut reversed = assessment(tenant_id, order_id, seller_id, 10_000, 1_000);
    reversed.status = MarketplaceCommissionAssessmentStatus::Reversed;
    let provider = Arc::new(FakeCommissionReader::new(vec![reversed]));
    let service = MarketplaceLedgerService::new(db.clone(), provider.clone());

    let result = service
        .post_order_with_receipt(
            port_context(tenant_id, actor_id, "reversed-assessment"),
            tenant_id,
            actor_id,
            "reversed-assessment",
            PostMarketplaceOrderLedgerInput {
                order_id,
                posted_at: Utc::now().fixed_offset(),
                expected_assessment_set_hash: None,
                expected_currency_code: None,
            },
        )
        .await;

    assert!(matches!(result, Err(MarketplaceLedgerError::Validation(_))));
    assert_eq!(provider.read_count(), 1);
    assert_eq!(transaction::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(receipt::Entity::find().count(&db).await.unwrap(), 0);
}

async fn setup_database() -> DatabaseConnection {
    let url = format!(
        "sqlite:file:marketplace_ledger_{}?mode=memory&cache=shared",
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

fn assessment(
    tenant_id: Uuid,
    order_id: Uuid,
    seller_id: Uuid,
    allocation_total: i64,
    commission: i64,
) -> MarketplaceCommissionAssessmentResponse {
    let now = Utc::now().fixed_offset();
    MarketplaceCommissionAssessmentResponse {
        id: Uuid::new_v4(),
        tenant_id,
        allocation_id: Uuid::new_v4(),
        order_id,
        order_line_item_id: Uuid::new_v4(),
        seller_id,
        listing_id: Uuid::new_v4(),
        rule_id: Uuid::new_v4(),
        rule_key: Uuid::new_v4(),
        rule_version: 1,
        currency_code: "USD".to_string(),
        allocation_total_amount: allocation_total,
        rate_bps: 1_000,
        fixed_amount: 0,
        commission_amount: commission,
        seller_proceeds_amount: allocation_total - commission,
        status: MarketplaceCommissionAssessmentStatus::Assessed,
        metadata: serde_json::json!({}),
        assessed_at: now,
        created_at: now,
    }
}

fn port_context(tenant_id: Uuid, actor_id: Uuid, key: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        format!("ledger-test-{}", Uuid::new_v4()),
    )
    .with_deadline(std::time::Duration::from_secs(5))
    .with_idempotency_key(key)
}

struct FakeCommissionReader {
    assessments: Vec<MarketplaceCommissionAssessmentResponse>,
    reads: AtomicUsize,
}

impl FakeCommissionReader {
    fn new(assessments: Vec<MarketplaceCommissionAssessmentResponse>) -> Self {
        Self {
            assessments,
            reads: AtomicUsize::new(0),
        }
    }

    fn read_count(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl MarketplaceCommissionReadPort for FakeCommissionReader {
    async fn read_assessment(
        &self,
        _context: PortContext,
        request: ReadMarketplaceCommissionAssessmentRequest,
    ) -> Result<MarketplaceCommissionAssessmentResponse, PortError> {
        self.assessments
            .iter()
            .find(|assessment| assessment.allocation_id == request.allocation_id)
            .cloned()
            .ok_or_else(|| PortError::not_found("test.not_found", "assessment not found"))
    }

    async fn list_assessments_by_order(
        &self,
        _context: PortContext,
        request: ListMarketplaceCommissionAssessmentsByOrderRequest,
    ) -> Result<Vec<MarketplaceCommissionAssessmentResponse>, PortError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self
            .assessments
            .iter()
            .filter(|assessment| assessment.order_id == request.order_id)
            .cloned()
            .collect())
    }

    async fn list_assessments_by_seller(
        &self,
        _context: PortContext,
        request: ListMarketplaceCommissionAssessmentsBySellerRequest,
    ) -> Result<MarketplaceCommissionAssessmentListResponse, PortError> {
        let items = self
            .assessments
            .iter()
            .filter(|assessment| assessment.seller_id == request.seller_id)
            .cloned()
            .collect::<Vec<_>>();
        Ok(MarketplaceCommissionAssessmentListResponse {
            total: items.len() as u64,
            items,
            page: request.page.max(1),
            per_page: request.per_page.max(1),
        })
    }

    async fn list_rules(
        &self,
        _context: PortContext,
        request: ListMarketplaceCommissionRulesRequest,
    ) -> Result<MarketplaceCommissionRuleListResponse, PortError> {
        Ok(MarketplaceCommissionRuleListResponse {
            items: Vec::new(),
            total: 0,
            page: request.page.max(1),
            per_page: request.per_page.max(1),
        })
    }
}

#[tokio::test]
async fn substituted_selected_assessment_refuses_receipt_and_can_retry() {
    let db = setup_database().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let order = Uuid::new_v4();
    let good = assessment(tenant, order, Uuid::new_v4(), 1_000, 100);
    let duplicate_line = MarketplaceCommissionAssessmentResponse {
        id: Uuid::new_v4(),
        allocation_id: Uuid::new_v4(),
        ..good.clone()
    };
    let input = PostMarketplaceOrderLedgerInput {
        order_id: order,
        posted_at: Utc::now().fixed_offset(),
        expected_assessment_set_hash: None,
        expected_currency_code: None,
    };
    for bad in [
        vec![MarketplaceCommissionAssessmentResponse {
            tenant_id: Uuid::new_v4(),
            ..good.clone()
        }],
        vec![MarketplaceCommissionAssessmentResponse {
            seller_id: Uuid::nil(),
            ..good.clone()
        }],
        vec![MarketplaceCommissionAssessmentResponse {
            rule_version: 0,
            ..good.clone()
        }],
        vec![good.clone(), duplicate_line],
    ] {
        let selected =
            MarketplaceLedgerService::new(db.clone(), Arc::new(FakeCommissionReader::new(bad)));
        assert!(matches!(
            selected
                .post_order_with_receipt(
                    port_context(tenant, actor, "same"),
                    tenant,
                    actor,
                    "same",
                    input.clone()
                )
                .await,
            Err(MarketplaceLedgerError::Validation(_))
        ));
        assert_eq!(transaction::Entity::find().count(&db).await.unwrap(), 0);
        assert_eq!(entry::Entity::find().count(&db).await.unwrap(), 0);
        assert_eq!(receipt::Entity::find().count(&db).await.unwrap(), 0);
    }
    let selected =
        MarketplaceLedgerService::new(db.clone(), Arc::new(FakeCommissionReader::new(vec![good])));
    let posted = selected
        .post_order_with_receipt(
            port_context(tenant, actor, "same"),
            tenant,
            actor,
            "same",
            input,
        )
        .await
        .unwrap();
    assert_eq!(posted.debit_total_amount, 1_000);
    assert_eq!(posted.credit_total_amount, 1_000);
    assert_eq!(receipt::Entity::find().count(&db).await.unwrap(), 1);
}

#[tokio::test]
async fn exact_assessment_precondition_rejects_substitution_before_receipt_and_replays() {
    use rustok_marketplace_balance_ports::{
        commission_assessment_set_hash, verify_ledger_assessment_postings,
    };
    let db = setup_database().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let order = Uuid::new_v4();
    let row = assessment(tenant, order, Uuid::new_v4(), 1000, 100);
    let expected = commission_assessment_set_hash(std::slice::from_ref(&row));
    let input = PostMarketplaceOrderLedgerInput {
        order_id: order,
        posted_at: Utc::now().fixed_offset(),
        expected_assessment_set_hash: Some(expected.clone()),
        expected_currency_code: Some(row.currency_code.clone()),
    };
    let mut wrong = row.clone();
    wrong.seller_id = Uuid::new_v4();
    let bad =
        MarketplaceLedgerService::new(db.clone(), Arc::new(FakeCommissionReader::new(vec![wrong])));
    assert!(
        bad.post_order_with_receipt(
            port_context(tenant, actor, "exact"),
            tenant,
            actor,
            "exact",
            input.clone()
        )
        .await
        .is_err()
    );
    assert_eq!(receipt::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(transaction::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(entry::Entity::find().count(&db).await.unwrap(), 0);
    let reader = Arc::new(FakeCommissionReader::new(vec![row]));
    let service = MarketplaceLedgerService::new(db.clone(), reader.clone());
    let posted = service
        .post_order_with_receipt(
            port_context(tenant, actor, "exact"),
            tenant,
            actor,
            "exact",
            input.clone(),
        )
        .await
        .unwrap();
    assert!(verify_ledger_assessment_postings(tenant, order, &posted, &expected).is_ok());
    let replay = service
        .post_order_with_receipt(
            port_context(tenant, actor, "exact"),
            tenant,
            actor,
            "exact",
            input.clone(),
        )
        .await
        .unwrap();
    assert_eq!(replay, posted);
    assert_eq!(reader.read_count(), 1);
    let mut bad_proof = input;
    bad_proof.expected_assessment_set_hash = Some("0".repeat(64));
    assert!(
        service
            .post_order_with_receipt(
                port_context(tenant, actor, "exact"),
                tenant,
                actor,
                "exact",
                bad_proof
            )
            .await
            .is_err()
    );
    assert_eq!(reader.read_count(), 1);
    assert_eq!(receipt::Entity::find().count(&db).await.unwrap(), 1);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL database in RUSTOK_BALANCE_TEST_DATABASE_URL"]
async fn postgres_verified_ledger_same_key_posts_once()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rustok_marketplace_balance_ports::{
        commission_assessment_set_hash, verify_ledger_assessment_postings,
    };
    use sea_orm::ConnectionTrait;
    let url = std::env::var("RUSTOK_BALANCE_TEST_DATABASE_URL")?;
    assert!(url.starts_with("postgres://") || url.starts_with("postgresql://"));
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let first = Database::connect(options.clone()).await?;
    let second = Database::connect(options).await?;
    let schema = format!("balance_ports_{}", Uuid::new_v4().simple());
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
        let rows = vec![
            assessment(tenant, order, Uuid::new_v4(), 10_000, 1_000),
            assessment(tenant, order, Uuid::new_v4(), 20_000, 2_000),
        ];
        let hash = commission_assessment_set_hash(&rows);
        let request = PostMarketplaceOrderLedgerInput {
            order_id: order,
            posted_at: Utc::now().fixed_offset(),
            expected_assessment_set_hash: Some(hash.clone()),
            expected_currency_code: Some(rows[0].currency_code.clone()),
        };
        let reader = Arc::new(FakeCommissionReader::new(rows));
        let a = MarketplaceLedgerService::new(first.clone(), reader.clone());
        let b = MarketplaceLedgerService::new(second.clone(), reader.clone());
        let mut foreign_currency = request.clone();
        foreign_currency.expected_currency_code = Some("JPY".into());
        assert!(
            a.post_order_with_receipt(
                port_context(tenant, actor, "exact"),
                tenant,
                actor,
                "exact",
                foreign_currency
            )
            .await
            .is_err()
        );
        assert_eq!(receipt::Entity::find().count(&first).await?, 0);
        let (left, right) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(
                a.post_order_with_receipt(
                    port_context(tenant, actor, "exact"),
                    tenant,
                    actor,
                    "exact",
                    request.clone()
                ),
                b.post_order_with_receipt(
                    port_context(tenant, actor, "exact"),
                    tenant,
                    actor,
                    "exact",
                    request.clone()
                ),
            )
        })
        .await?;
        let left = left?;
        assert_eq!(left, right?);
        let evidence = verify_ledger_assessment_postings(tenant, order, &left, &hash)?;
        assert_eq!(evidence.assessment_count, 2);
        assert_eq!(evidence.commission_total_amount, 3_000);
        assert_eq!(evidence.seller_proceeds_total_amount, 27_000);
        assert_eq!(receipt::Entity::find().count(&first).await?, 1);
        assert_eq!(transaction::Entity::find().count(&first).await?, 1);
        assert_eq!(entry::Entity::find().count(&first).await?, 6);
        let before = reader.read_count();
        assert_eq!(
            left,
            b.post_order_with_receipt(
                port_context(tenant, actor, "exact"),
                tenant,
                actor,
                "exact",
                request
            )
            .await?
        );
        assert_eq!(reader.read_count(), before);
        use rustok_marketplace_balance_ports::{
            MarketplaceLedgerReversalKind, MarketplaceLedgerReversalLineInput,
            MarketplaceSellerBalanceBucket, PostMarketplaceLedgerReversalInput,
            verify_ledger_reversal_response,
        };
        let payable = left
            .entries
            .iter()
            .find(|e| e.account_code == MarketplaceLedgerAccountCode::SellerPayable)
            .unwrap();
        let reversal_input = PostMarketplaceLedgerReversalInput {
            kind: MarketplaceLedgerReversalKind::Refund,
            source_id: Uuid::new_v4(),
            order_id: order,
            currency_code: " usd ".into(),
            reversed_at: Utc::now().fixed_offset(),
            lines: vec![MarketplaceLedgerReversalLineInput {
                assessment_id: payable.assessment_id,
                allocation_id: payable.allocation_id,
                order_line_item_id: payable.order_line_item_id,
                seller_id: payable.seller_id.unwrap(),
                commission_amount: 100,
                seller_amount: 900,
                seller_balance_bucket: MarketplaceSellerBalanceBucket::Pending,
            }],
            metadata: serde_json::json!({}),
        };
        let posted = a
            .post_reversal_with_receipt(
                port_context(tenant, actor, "rev"),
                tenant,
                actor,
                "rev",
                reversal_input.clone(),
            )
            .await?;
        verify_ledger_reversal_response(tenant, &reversal_input, &posted)?;
        let replay = b
            .post_reversal_with_receipt(
                port_context(tenant, actor, "rev"),
                tenant,
                actor,
                "rev",
                reversal_input,
            )
            .await?;
        assert_eq!(posted, replay);
        assert_eq!(receipt::Entity::find().count(&first).await?, 2);
        assert_eq!(transaction::Entity::find().count(&first).await?, 2);
        assert_eq!(entry::Entity::find().count(&first).await?, 9);
        assert_eq!(reader.read_count(), before);

        Ok(())
    }
    .await;
    second
        .execute_unprepared("SET search_path TO public")
        .await?;
    first
        .execute_unprepared(&format!(
            "SET search_path TO public; DROP SCHEMA \"{schema}\" CASCADE"
        ))
        .await?;
    result
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL database in RUSTOK_BALANCE_TEST_DATABASE_URL"]
async fn postgres_selected_accounting_bridge_exact_post_partial_and_full_storno()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use crate::{
        ACCOUNT_COMMISSION_REVENUE, ACCOUNT_MARKETPLACE_CLEARING, ACCOUNT_SELLER_PAYABLE,
        MarketplaceAccountingBridge,
    };
    use rustok_accounting::{AccountType, AccountingJournalService, CreateAccountInput};
    use rustok_core::MigrationSource;
    use rustok_marketplace_balance_ports::{
        MarketplaceLedgerReversalKind, MarketplaceLedgerReversalLineInput,
        MarketplaceSellerBalanceBucket, PostMarketplaceLedgerReversalInput,
    };
    use sea_orm::ConnectionTrait;
    let url = std::env::var("RUSTOK_BALANCE_TEST_DATABASE_URL")?;
    assert!(url.starts_with("postgres://") || url.starts_with("postgresql://"));
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;
    let schema = format!("balance_accounting_{}", Uuid::new_v4().simple());
    db.execute_unprepared(&format!(
        "CREATE SCHEMA \"{schema}\"; SET search_path TO \"{schema}\""
    ))
    .await?;
    let result: Result<(), Box<dyn std::error::Error + Send + Sync>> = async {
        db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY)")
            .await?;
        let manager = SchemaManager::new(&db);
        for migration in rustok_accounting::AccountingModule.migrations() {
            migration.up(&manager).await?;
        }
        for migration in crate::migrations::migrations() {
            migration.up(&manager).await?;
        }
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let seller = Uuid::new_v4();
        db.execute_unprepared(&format!("INSERT INTO tenants (id) VALUES ('{tenant}')"))
            .await?;
        let accounting = AccountingJournalService::new(db.clone());
        for (code, account_type, track_party) in [
            (ACCOUNT_MARKETPLACE_CLEARING, AccountType::Liability, false),
            (ACCOUNT_COMMISSION_REVENUE, AccountType::Revenue, false),
            (ACCOUNT_SELLER_PAYABLE, AccountType::Liability, true),
        ] {
            accounting
                .create_account(
                    port_context(tenant, actor, &format!("account-{code}")),
                    CreateAccountInput {
                        code: code.into(),
                        name: code.into(),
                        account_type,
                        currency_code: Some("USD".into()),
                        track_party: Some(track_party),
                        track_contract: None,
                        track_item: Some(true),
                        track_warehouse: None,
                    },
                )
                .await?;
        }
        let order1 = Uuid::new_v4();
        let order2 = Uuid::new_v4();
        let row1 = assessment(tenant, order1, seller, 1000, 100);
        let row2 = assessment(tenant, order2, seller, 2000, 0);
        let reader = Arc::new(FakeCommissionReader::new(vec![row1.clone(), row2.clone()]));
        let balance = MarketplaceLedgerService::new(db.clone(), reader.clone());
        let selected = rustok_accounting::in_process_accounting_journal_runtime(db.clone());
        let bridge = MarketplaceAccountingBridge::new(selected.clone());
        let mut originals = Vec::new();
        for (index, row) in [row1.clone(), row2.clone()].iter().enumerate() {
            let key = format!("ledger-{index}");
            let ledger = balance
                .post_order_with_receipt(
                    port_context(tenant, actor, &key),
                    tenant,
                    actor,
                    &key,
                    PostMarketplaceOrderLedgerInput {
                        order_id: row.order_id,
                        posted_at: Utc::now().fixed_offset(),
                        expected_assessment_set_hash: None,
                        expected_currency_code: None,
                    },
                )
                .await?;
            let key = format!("gl-{index}");
            let journal = bridge
                .post_to_general_ledger(port_context(tenant, actor, &key), &ledger, "USD")
                .await?;
            assert_eq!(
                journal,
                bridge
                    .post_to_general_ledger(port_context(tenant, actor, &key), &ledger, "USD")
                    .await?
            );
            assert_eq!(
                journal.postings.len(),
                if row.commission_amount == 0 { 2 } else { 3 }
            );
            originals.push(journal);
        }
        assert!(
            selected
                .read_port()
                .read_transaction(
                    port_context(Uuid::new_v4(), actor, "foreign"),
                    originals[0].id
                )
                .await
                .is_err()
        );

        let reverse = |row: &MarketplaceCommissionAssessmentResponse, fee, proceeds| {
            PostMarketplaceLedgerReversalInput {
                kind: MarketplaceLedgerReversalKind::Refund,
                source_id: Uuid::new_v4(),
                order_id: row.order_id,
                currency_code: "USD".into(),
                reversed_at: Utc::now().fixed_offset(),
                lines: vec![MarketplaceLedgerReversalLineInput {
                    assessment_id: row.id,
                    allocation_id: row.allocation_id,
                    order_line_item_id: row.order_line_item_id,
                    seller_id: row.seller_id,
                    commission_amount: fee,
                    seller_amount: proceeds,
                    seller_balance_bucket: MarketplaceSellerBalanceBucket::Pending,
                }],
                metadata: serde_json::json!({}),
            }
        };
        let partial = balance
            .post_reversal_with_receipt(
                port_context(tenant, actor, "partial"),
                tenant,
                actor,
                "partial",
                reverse(&row1, 10, 90),
            )
            .await?;
        assert!(
            bridge
                .post_storno_reversal(
                    port_context(tenant, actor, "partial-storno"),
                    originals[0].id,
                    &partial
                )
                .await
                .is_err()
        );
        let header_count = |db: DatabaseConnection| async move {
            db.query_one_raw(sea_orm::Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS n FROM accounting_journal_transactions",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get_by::<i64, _>("n")
            .unwrap()
        };
        assert_eq!(header_count(db.clone()).await, 2);
        let correction = bridge
            .post_to_general_ledger(
                port_context(tenant, actor, "partial-exact"),
                &partial.transaction,
                "USD",
            )
            .await?;
        assert!(!correction.is_storno);
        assert_eq!(
            correction
                .postings
                .iter()
                .filter(|p| p.direction.is_debit())
                .map(|p| p.amount_minor)
                .sum::<i64>(),
            100
        );
        let full = balance
            .post_reversal_with_receipt(
                port_context(tenant, actor, "full"),
                tenant,
                actor,
                "full",
                reverse(&row2, 0, 2000),
            )
            .await?;
        // Same other-tenant/order identity must fail before posting a full reversal.
        assert!(
            bridge
                .post_storno_reversal(
                    port_context(tenant, actor, "wrong-original"),
                    originals[0].id,
                    &full
                )
                .await
                .is_err()
        );
        let storno = bridge
            .post_storno_reversal(
                port_context(tenant, actor, "full-storno"),
                originals[1].id,
                &full,
            )
            .await?;
        assert!(storno.is_storno);
        assert_eq!(storno.reverses_transaction_id, Some(originals[1].id));
        assert_eq!(
            storno,
            bridge
                .post_storno_reversal(
                    port_context(tenant, actor, "full-storno"),
                    originals[1].id,
                    &full
                )
                .await?
        );
        assert_eq!(header_count(db.clone()).await, 4);
        assert_eq!(
            selected
                .read_port()
                .read_transaction(port_context(tenant, actor, "read"), originals[0].id)
                .await?,
            originals[0]
        );
        Ok(())
    }
    .await;
    db.execute_unprepared(&format!(
        "SET search_path TO public; DROP SCHEMA \"{schema}\" CASCADE"
    ))
    .await?;
    result
}
