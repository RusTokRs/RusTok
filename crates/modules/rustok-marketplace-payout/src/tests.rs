use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use chrono::{Duration, Utc};
use rustok_api::{PortActor, PortContext, PortError};
use rustok_marketplace_balance_ports::{
    ListMarketplaceSellerLedgerEntriesRequest, MarketplaceLedgerAccountCode,
    MarketplaceLedgerEntryDirection, MarketplaceLedgerEntryListResponse,
    MarketplaceLedgerEntryResponse, MarketplaceLedgerReadPort,
    MarketplaceLedgerTransactionResponse, ReadMarketplaceOrderLedgerRequest,
    ReadMarketplaceSellerLedgerEntriesByIdsRequest,
};
use sea_orm::{ConnectOptions, Database, DatabaseConnection, EntityTrait, PaginatorTrait};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use crate::MarketplacePayoutService;
use crate::dto::ScheduleMarketplacePayoutInput;
use crate::entities::{item, payout, schedule_receipt};
use crate::error::MarketplacePayoutError;

#[tokio::test]
async fn payout_schedule_is_atomic_replay_safe_and_entry_unique() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let seller_id = Uuid::new_v4();
    let entries = vec![
        seller_payable_entry(tenant_id, seller_id, 1_000),
        seller_payable_entry(tenant_id, seller_id, 2_000),
    ];
    let provider = Arc::new(FakeLedgerReader::new(entries.clone()));
    let service = MarketplacePayoutService::new(db.clone(), provider.clone());
    let input = ScheduleMarketplacePayoutInput {
        seller_id,
        currency_code: "usd".to_string(),
        ledger_entry_ids: vec![entries[1].id, entries[0].id],
        scheduled_for: Utc::now().fixed_offset() + Duration::hours(1),
        destination_reference: Some("seller-bank-account".to_string()),
        metadata: serde_json::json!({"source": "operator"}),
    };

    let scheduled = service
        .schedule_with_receipt(
            port_context(tenant_id, actor_id, "schedule-payout"),
            tenant_id,
            actor_id,
            "schedule-payout",
            input.clone(),
        )
        .await
        .unwrap();
    assert_eq!(scheduled.total_amount, 3_000);
    assert_eq!(scheduled.items.len(), 2);
    assert_eq!(scheduled.currency_code, "USD");
    assert_eq!(provider.read_count(), 1);

    let replayed = service
        .schedule_with_receipt(
            port_context(tenant_id, actor_id, "schedule-payout"),
            tenant_id,
            actor_id,
            "schedule-payout",
            input.clone(),
        )
        .await
        .unwrap();
    assert_eq!(replayed, scheduled);
    assert_eq!(
        provider.read_count(),
        1,
        "receipt replay must precede ledger reads"
    );

    let conflict = service
        .schedule_with_receipt(
            port_context(tenant_id, actor_id, "schedule-payout"),
            tenant_id,
            actor_id,
            "schedule-payout",
            ScheduleMarketplacePayoutInput {
                scheduled_for: input.scheduled_for + Duration::minutes(1),
                ..input.clone()
            },
        )
        .await;
    assert!(matches!(
        conflict,
        Err(MarketplacePayoutError::IdempotencyConflict)
    ));
    assert_eq!(provider.read_count(), 1);

    let second_key = service
        .schedule_with_receipt(
            port_context(tenant_id, actor_id, "schedule-payout-second-key"),
            tenant_id,
            actor_id,
            "schedule-payout-second-key",
            input,
        )
        .await;
    assert!(matches!(
        second_key,
        Err(MarketplacePayoutError::LedgerEntryAlreadyAssigned(_))
    ));
    assert_eq!(provider.read_count(), 2);
    assert_eq!(payout::Entity::find().count(&db).await.unwrap(), 1);
    assert_eq!(item::Entity::find().count(&db).await.unwrap(), 2);
    assert_eq!(
        schedule_receipt::Entity::find().count(&db).await.unwrap(),
        1
    );
}

#[tokio::test]
async fn non_credit_seller_payable_entry_is_rejected_before_receipt_admission() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let seller_id = Uuid::new_v4();
    let mut entry = seller_payable_entry(tenant_id, seller_id, 1_000);
    entry.direction = MarketplaceLedgerEntryDirection::Debit;
    let provider = Arc::new(FakeLedgerReader::new(vec![entry.clone()]));
    let service = MarketplacePayoutService::new(db.clone(), provider.clone());

    let result = service
        .schedule_with_receipt(
            port_context(tenant_id, actor_id, "invalid-entry"),
            tenant_id,
            actor_id,
            "invalid-entry",
            ScheduleMarketplacePayoutInput {
                seller_id,
                currency_code: "USD".to_string(),
                ledger_entry_ids: vec![entry.id],
                scheduled_for: Utc::now().fixed_offset(),
                destination_reference: None,
                metadata: serde_json::json!({}),
            },
        )
        .await;

    assert!(matches!(result, Err(MarketplacePayoutError::Validation(_))));
    assert_eq!(provider.read_count(), 1);
    assert_eq!(payout::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(
        schedule_receipt::Entity::find().count(&db).await.unwrap(),
        0
    );
}

async fn setup_database() -> DatabaseConnection {
    let url = format!(
        "sqlite:file:marketplace_payout_{}?mode=memory&cache=shared",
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

fn seller_payable_entry(
    tenant_id: Uuid,
    seller_id: Uuid,
    amount: i64,
) -> MarketplaceLedgerEntryResponse {
    MarketplaceLedgerEntryResponse {
        id: Uuid::new_v4(),
        tenant_id,
        transaction_id: Uuid::new_v4(),
        order_id: Uuid::new_v4(),
        assessment_id: Uuid::new_v4(),
        allocation_id: Uuid::new_v4(),
        order_line_item_id: Uuid::new_v4(),
        seller_id: Some(seller_id),
        account_code: MarketplaceLedgerAccountCode::SellerPayable,
        direction: MarketplaceLedgerEntryDirection::Credit,
        currency_code: "USD".to_string(),
        amount,
        metadata: serde_json::json!({}),
        created_at: Utc::now().fixed_offset(),
    }
}

fn port_context(tenant_id: Uuid, actor_id: Uuid, key: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        format!("payout-test-{}", Uuid::new_v4()),
    )
    .with_deadline(std::time::Duration::from_secs(5))
    .with_idempotency_key(key)
}

struct FakeLedgerReader {
    entries: Vec<MarketplaceLedgerEntryResponse>,
    reads: AtomicUsize,
    exact_response: bool,
}

impl FakeLedgerReader {
    fn new(entries: Vec<MarketplaceLedgerEntryResponse>) -> Self {
        Self {
            entries,
            reads: AtomicUsize::new(0),
            exact_response: false,
        }
    }

    fn read_count(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl MarketplaceLedgerReadPort for FakeLedgerReader {
    async fn read_order_ledger(
        &self,
        _context: PortContext,
        _request: ReadMarketplaceOrderLedgerRequest,
    ) -> Result<MarketplaceLedgerTransactionResponse, PortError> {
        Err(PortError::not_found(
            "test.not_found",
            "order ledger is not used by payout fixtures",
        ))
    }

    async fn list_seller_entries(
        &self,
        _context: PortContext,
        _request: ListMarketplaceSellerLedgerEntriesRequest,
    ) -> Result<MarketplaceLedgerEntryListResponse, PortError> {
        panic!("Payout must not scan a seller's paginated history")
    }

    async fn read_seller_entries_by_ids(
        &self,
        _context: PortContext,
        request: ReadMarketplaceSellerLedgerEntriesByIdsRequest,
    ) -> Result<Vec<MarketplaceLedgerEntryResponse>, PortError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.exact_response {
            return Ok(self.entries.clone());
        }
        Ok(self
            .entries
            .iter()
            .filter(|entry| {
                entry.seller_id == Some(request.seller_id)
                    && entry.currency_code == request.currency_code
                    && request.ledger_entry_ids.contains(&entry.id)
            })
            .cloned()
            .collect())
    }
}

fn schedule_input(seller_id: Uuid, ids: Vec<Uuid>) -> ScheduleMarketplacePayoutInput {
    ScheduleMarketplacePayoutInput {
        seller_id,
        currency_code: "USD".into(),
        ledger_entry_ids: ids,
        scheduled_for: Utc::now().fixed_offset() + Duration::hours(1),
        destination_reference: None,
        metadata: serde_json::json!({}),
    }
}

#[tokio::test]
async fn exact_selection_rejects_extra_duplicate_foreign_and_missing_before_receipt() {
    let db = setup_database().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let seller = Uuid::new_v4();
    let first = seller_payable_entry(tenant, seller, 1000);
    let second = seller_payable_entry(tenant, seller, 2000);
    let input = schedule_input(seller, vec![first.id, second.id]);
    let mut wrong_tenant = second.clone();
    wrong_tenant.tenant_id = Uuid::new_v4();
    let mut wrong_seller = second.clone();
    wrong_seller.seller_id = Some(Uuid::new_v4());
    let mut wrong_currency = second.clone();
    wrong_currency.currency_code = "EUR".into();
    let mut wrong_provenance = second.clone();
    wrong_provenance.allocation_id = Uuid::nil();
    for entries in [
        vec![first.clone()],
        vec![first.clone(), first.clone(), second.clone()],
        vec![
            first.clone(),
            second.clone(),
            seller_payable_entry(tenant, seller, 10),
        ],
        vec![first.clone(), wrong_tenant],
        vec![first.clone(), wrong_seller],
        vec![first.clone(), wrong_currency],
        vec![first.clone(), wrong_provenance],
    ] {
        let provider = Arc::new(FakeLedgerReader {
            entries,
            reads: AtomicUsize::new(0),
            exact_response: true,
        });
        let service = MarketplacePayoutService::new(db.clone(), provider.clone());
        assert!(
            service
                .schedule_with_receipt(
                    port_context(tenant, actor, "exact"),
                    tenant,
                    actor,
                    "exact",
                    input.clone()
                )
                .await
                .is_err()
        );
        assert_eq!(provider.read_count(), 1);
        assert_eq!(
            schedule_receipt::Entity::find().count(&db).await.unwrap(),
            0
        );
        assert_eq!(payout::Entity::find().count(&db).await.unwrap(), 0);
        assert_eq!(item::Entity::find().count(&db).await.unwrap(), 0);
    }
    let provider = Arc::new(FakeLedgerReader::new(vec![second, first]));
    let service = crate::in_process_marketplace_payout_runtime(db.clone(), provider.clone());
    let valid = service
        .command_port()
        .schedule_payout(port_context(tenant, actor, "exact"), input.clone())
        .await
        .unwrap();
    assert_eq!(valid.total_amount, 3000);
    assert_eq!(valid.items.len(), 2);
    assert_eq!(
        service
            .command_port()
            .schedule_payout(port_context(tenant, actor, "exact"), input)
            .await
            .unwrap(),
        valid
    );
    assert_eq!(provider.read_count(), 1);
}

struct CommissionFixture(
    Vec<rustok_marketplace_commission_ports::MarketplaceCommissionAssessmentResponse>,
);

#[async_trait]
impl rustok_marketplace_commission_ports::MarketplaceCommissionReadPort for CommissionFixture {
    async fn read_assessment(
        &self,
        _: PortContext,
        _: rustok_marketplace_commission_ports::ReadMarketplaceCommissionAssessmentRequest,
    ) -> Result<
        rustok_marketplace_commission_ports::MarketplaceCommissionAssessmentResponse,
        PortError,
    > {
        unreachable!()
    }
    async fn list_assessments_by_order(
        &self,
        _: PortContext,
        request: rustok_marketplace_commission_ports::ListMarketplaceCommissionAssessmentsByOrderRequest,
    ) -> Result<
        Vec<rustok_marketplace_commission_ports::MarketplaceCommissionAssessmentResponse>,
        PortError,
    > {
        Ok(self
            .0
            .iter()
            .filter(|row| row.order_id == request.order_id)
            .cloned()
            .collect())
    }
    async fn list_assessments_by_seller(
        &self,
        _: PortContext,
        _: rustok_marketplace_commission_ports::ListMarketplaceCommissionAssessmentsBySellerRequest,
    ) -> Result<
        rustok_marketplace_commission_ports::MarketplaceCommissionAssessmentListResponse,
        PortError,
    > {
        unreachable!()
    }
    async fn list_rules(
        &self,
        _: PortContext,
        _: rustok_marketplace_commission_ports::ListMarketplaceCommissionRulesRequest,
    ) -> Result<rustok_marketplace_commission_ports::MarketplaceCommissionRuleListResponse, PortError>
    {
        unreachable!()
    }
}

fn assessment(
    tenant: Uuid,
    order: Uuid,
    seller: Uuid,
    amount: i64,
) -> rustok_marketplace_commission_ports::MarketplaceCommissionAssessmentResponse {
    use rustok_marketplace_commission_ports::{
        MarketplaceCommissionAssessmentResponse, MarketplaceCommissionAssessmentStatus,
    };
    let now = Utc::now().fixed_offset();
    MarketplaceCommissionAssessmentResponse {
        id: Uuid::new_v4(),
        tenant_id: tenant,
        allocation_id: Uuid::new_v4(),
        order_id: order,
        order_line_item_id: Uuid::new_v4(),
        seller_id: seller,
        listing_id: Uuid::new_v4(),
        rule_id: Uuid::new_v4(),
        rule_key: Uuid::new_v4(),
        rule_version: 1,
        currency_code: "USD".into(),
        allocation_total_amount: amount,
        rate_bps: 1000,
        fixed_amount: 0,
        commission_amount: amount / 10,
        seller_proceeds_amount: amount - amount / 10,
        status: MarketplaceCommissionAssessmentStatus::Assessed,
        metadata: serde_json::json!({}),
        assessed_at: now,
        created_at: now,
    }
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL in RUSTOK_PAYOUT_TEST_DATABASE_URL"]
async fn postgres_selected_ledger_exact_ids_and_competing_payouts_commit_once()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rustok_marketplace_balance_ports::PostMarketplaceOrderLedgerInput;
    use sea_orm::ConnectionTrait;
    let url = std::env::var("RUSTOK_PAYOUT_TEST_DATABASE_URL")?;
    assert!(url.starts_with("postgres://") || url.starts_with("postgresql://"));
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let a = Database::connect(options.clone()).await?;
    let b = Database::connect(options).await?;
    let schema = format!("payout_ports_{}", Uuid::new_v4().simple());
    a.execute_unprepared(&format!(
        "CREATE SCHEMA \"{schema}\"; SET search_path TO \"{schema}\""
    ))
    .await?;
    b.execute_unprepared(&format!("SET search_path TO \"{schema}\""))
        .await?;
    let result: Result<(), Box<dyn std::error::Error + Send + Sync>> = async {
        let manager = SchemaManager::new(&a);
        for migration in rustok_marketplace_balance::migrations::migrations() {
            migration.up(&manager).await?;
        }
        for migration in crate::migrations::migrations() {
            migration.up(&manager).await?;
        }
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let order = Uuid::new_v4();
        let seller = Uuid::new_v4();
        let other = Uuid::new_v4();
        let rows = vec![
            assessment(tenant, order, seller, 1000),
            assessment(tenant, order, seller, 2000),
            assessment(tenant, order, seller, 3000),
            assessment(tenant, order, other, 5000),
        ];
        let ledger = rustok_marketplace_balance::in_process_marketplace_ledger_runtime(
            a.clone(),
            Arc::new(CommissionFixture(rows)),
        );
        let posted = ledger
            .command_port()
            .post_order_commissions(
                port_context(tenant, actor, "post"),
                PostMarketplaceOrderLedgerInput {
                    order_id: order,
                    posted_at: Utc::now().fixed_offset(),
                    expected_assessment_set_hash: None,
                    expected_currency_code: None,
                },
            )
            .await?;
        let ids = posted
            .entries
            .iter()
            .filter(|item| item.seller_id == Some(seller))
            .map(|item| item.id)
            .collect::<Vec<_>>();
        let other_id = posted
            .entries
            .iter()
            .find(|item| item.seller_id == Some(other))
            .unwrap()
            .id;
        assert_eq!(ids.len(), 3);
        let exact = ReadMarketplaceSellerLedgerEntriesByIdsRequest {
            seller_id: seller,
            currency_code: "USD".into(),
            ledger_entry_ids: vec![ids[0], other_id, Uuid::new_v4()],
        };
        let found = ledger
            .read_port()
            .read_seller_entries_by_ids(port_context(tenant, actor, "read"), exact.clone())
            .await?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, ids[0]);
        assert!(
            ledger
                .read_port()
                .read_seller_entries_by_ids(port_context(Uuid::new_v4(), actor, "foreign"), exact)
                .await?
                .is_empty()
        );
        let first = crate::in_process_marketplace_payout_runtime(a.clone(), ledger.read_port());
        let ledger_b = rustok_marketplace_balance::in_process_marketplace_ledger_runtime(
            b.clone(),
            Arc::new(CommissionFixture(vec![])),
        );
        let second = crate::in_process_marketplace_payout_runtime(b.clone(), ledger_b.read_port());
        let bad = schedule_input(seller, vec![ids[0], other_id]);
        assert!(
            first
                .command_port()
                .schedule_payout(port_context(tenant, actor, "foreign-entry"), bad)
                .await
                .is_err()
        );
        assert_eq!(schedule_receipt::Entity::find().count(&a).await?, 0);
        let left_input = schedule_input(seller, vec![ids[0], ids[1]]);
        let right_input = schedule_input(seller, vec![ids[0], ids[2]]);
        let left_port = first.command_port();
        let right_port = second.command_port();
        let (left, right) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            tokio::join!(
                left_port.schedule_payout(port_context(tenant, actor, "left"), left_input.clone()),
                right_port
                    .schedule_payout(port_context(tenant, actor, "right"), right_input.clone())
            )
        })
        .await?;
        let (winner, key, input, loser) = match (left, right) {
            (Ok(winner), Err(loser)) => (winner, "left", left_input, loser),
            (Err(loser), Ok(winner)) => (winner, "right", right_input, loser),
            other => panic!("expected exactly one winner: {other:?}"),
        };
        assert_eq!(
            loser.code,
            "marketplace_payout.ledger_entry_already_assigned"
        );
        assert_eq!(payout::Entity::find().count(&a).await?, 1);
        assert_eq!(item::Entity::find().count(&a).await?, 2);
        assert_eq!(schedule_receipt::Entity::find().count(&a).await?, 1);
        let isolated_reader = Arc::new(FakeLedgerReader::new(vec![]));
        let replay =
            crate::in_process_marketplace_payout_runtime(b.clone(), isolated_reader.clone());
        assert_eq!(
            replay
                .command_port()
                .schedule_payout(port_context(tenant, actor, key), input)
                .await?,
            winner
        );
        assert_eq!(isolated_reader.read_count(), 0);
        assert_eq!(
            replay
                .read_port()
                .read_payout(
                    port_context(tenant, actor, "read"),
                    crate::ReadMarketplacePayoutRequest {
                        payout_id: winner.id
                    }
                )
                .await?,
            winner
        );
        Ok(())
    }
    .await;
    b.execute_unprepared("SET search_path TO public").await?;
    a.execute_unprepared(&format!(
        "SET search_path TO public; DROP SCHEMA \"{schema}\" CASCADE"
    ))
    .await?;
    result
}

#[tokio::test]
async fn corrupted_saved_assignment_refuses_replay_without_ledger_read() {
    use sea_orm::{ActiveModelTrait, Set};
    let db = setup_database().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let seller = Uuid::new_v4();
    let row = seller_payable_entry(tenant, seller, 1000);
    let input = schedule_input(seller, vec![row.id]);
    let provider = Arc::new(FakeLedgerReader::new(vec![row]));
    let service = MarketplacePayoutService::new(db.clone(), provider.clone());
    let mut posted = service
        .schedule_with_receipt(
            port_context(tenant, actor, "replay"),
            tenant,
            actor,
            "replay",
            input.clone(),
        )
        .await
        .unwrap();
    posted.items[0].ledger_entry_id = Uuid::new_v4();
    let saved = schedule_receipt::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let mut updated: schedule_receipt::ActiveModel = saved.into();
    updated.response_json = Set(Some(serde_json::to_value(posted).unwrap()));
    updated.update(&db).await.unwrap();
    assert!(matches!(
        service
            .schedule_with_receipt(
                port_context(tenant, actor, "replay"),
                tenant,
                actor,
                "replay",
                input
            )
            .await,
        Err(MarketplacePayoutError::ReceiptCorrupt)
    ));
    assert_eq!(provider.read_count(), 1);
}
