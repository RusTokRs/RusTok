use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header::AUTHORIZATION},
};
use rustok_accounting::{
    AccountType, AccountingDocumentPostingPort, AccountingJournalPort, AccountingJournalService,
    AccountingModule, CreateAccountInput, JournalListQuery, LINKED_CHARGEBACK_OPERATION,
    LINKED_REFUND_OPERATION, LinkedChargebackRequest, LinkedRefundRequest, LinkedSettlementRequest,
    PostingDirection, PostingRule, PostingRuleAmount, PostingRuleRequest,
    SETTLEMENT_MARKETPLACE_FEE_RULE, SETTLEMENT_NET_RULE, SETTLEMENT_PROVIDER_FEE_RULE,
};
use rustok_api::{
    HostRuntimeContext, ModuleEffectivePolicyDecisionView, ModuleEffectivePolicySelectionSource,
    ModuleEffectivePolicyView, Permission, PortActor, PortContext, PortError, PortErrorKind,
    context::{
        AuthContext, AuthContextExtension, AuthPrincipalContext, AuthPrincipalContextExtension,
        AuthPrincipalKind, TenantContext, TenantContextExtension,
    },
    module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_core::{MigrationSource, ModuleRegistry, ModuleRuntimeExtensions, RusToKModule};
use rustok_digital_key::{
    DigitalKeyModule, controllers::axum_router, integrations::DocumentPostingProvider,
};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement, Value};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use tower::ServiceExt;
use uuid::Uuid;

use crate::build_runtime_extensions;

#[test]
fn document_posting_provider_requires_both_selected_owners() {
    let empty = ModuleRegistry::new();
    let digital_key = ModuleRegistry::new().register(DigitalKeyModule);
    let accounting = ModuleRegistry::new().register(AccountingModule);
    let both = ModuleRegistry::new()
        .register(DigitalKeyModule)
        .register(AccountingModule);
    for (registry, expected) in [
        (empty, false),
        (digital_key, false),
        (accounting, false),
        (both, true),
    ] {
        let extensions = build_runtime_extensions(&registry).unwrap();
        assert_eq!(extensions.contains::<DocumentPostingProvider>(), expected);
        assert_eq!(
            extensions
                .get::<rustok_runtime::ModuleWorkRegistrations>()
                .is_some_and(|workers| !workers.is_empty()),
            expected,
        );
    }
}

const SELECTED_JOURNAL: Uuid = Uuid::from_u128(42);

struct SelectedAccounting;

impl MigrationSource for SelectedAccounting {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        Vec::new()
    }
}

#[async_trait::async_trait]
impl RusToKModule for SelectedAccounting {
    fn slug(&self) -> &'static str {
        "accounting"
    }

    fn name(&self) -> &'static str {
        "Selected Accounting"
    }

    fn description(&self) -> &'static str {
        "Explicit posting provider fixture"
    }

    fn version(&self) -> &'static str {
        "0.1.0"
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        extensions.insert(DocumentPostingProvider(|_| Arc::new(Self)));
        Ok(())
    }
}

#[async_trait::async_trait]
impl AccountingDocumentPostingPort for SelectedAccounting {
    async fn post_document(
        &self,
        _context: PortContext,
        _request: PostingRuleRequest,
        _initiated_by: Option<Uuid>,
    ) -> Result<Uuid, PortError> {
        Ok(SELECTED_JOURNAL)
    }
}

struct TenantPolicy {
    accounting: AtomicBool,
    flex: AtomicBool,
}

impl TenantPolicy {
    fn new(accounting: bool) -> Self {
        Self {
            accounting: AtomicBool::new(accounting),
            flex: AtomicBool::new(true),
        }
    }
}

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for TenantPolicy {
    async fn resolve(
        &self,
        _: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        Ok(ModuleEffectivePolicyView {
            policy_revision: "test".into(),
            decisions: [
                ("digital_key", true),
                ("accounting", self.accounting.load(Ordering::SeqCst)),
                ("flex", self.flex.load(Ordering::SeqCst)),
            ]
            .into_iter()
            .map(|(slug, enabled)| ModuleEffectivePolicyDecisionView {
                module_slug: slug.into(),
                enabled,
                selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                policy_revision: "test".into(),
                denial_reasons: vec![],
            })
            .collect(),
        })
    }
}

fn posting_router(db: &DatabaseConnection, registry: &ModuleRegistry, accounting: bool) -> Router {
    policy_router(db, registry, Arc::new(TenantPolicy::new(accounting)))
}

fn policy_router(
    db: &DatabaseConnection,
    registry: &ModuleRegistry,
    policy: Arc<TenantPolicy>,
) -> Router {
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(SharedModuleEffectivePolicyReader(policy));
    let host = build_runtime_extensions(registry)
        .unwrap()
        .apply_to_host_runtime(host);
    axum_router(&host)
        .unwrap()
        .merge(rustok_accounting::controllers::axum_router(&host).unwrap())
}

async fn post_stock(
    app: &Router,
    tenant: Uuid,
    operator: Uuid,
    permissions: Vec<Permission>,
    operation: &str,
    document: Uuid,
) -> (StatusCode, serde_json::Value) {
    let request = Request::post(format!(
        "/api/digital-keys/accounting/{operation}/{document}"
    ));
    send(app, tenant, operator, permissions, request).await
}

async fn send(
    app: &Router,
    tenant: Uuid,
    operator: Uuid,
    permissions: Vec<Permission>,
    request: axum::http::request::Builder,
) -> (StatusCode, serde_json::Value) {
    let request = request
        .header(AUTHORIZATION, "Bearer test")
        .extension(TenantContextExtension(TenantContext {
            id: tenant,
            name: "Test".into(),
            slug: "test".into(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".into(),
            is_active: true,
        }))
        .extension(AuthContextExtension(AuthContext {
            user_id: operator,
            session_id: Uuid::new_v4(),
            tenant_id: tenant,
            permissions,
            scopes: vec![],
            client_id: None,
            grant_type: "direct".into(),
        }))
        .extension(AuthPrincipalContextExtension(AuthPrincipalContext::new(
            AuthPrincipalKind::DirectUser,
        )))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

async fn insert_fixture<const N: usize>(db: &DatabaseConnection, sql: &str, values: [Value; N]) {
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        sql,
        values,
    ))
    .await
    .unwrap();
}

async fn pending_stock_fixture(
    db: &DatabaseConnection,
    tenant: Uuid,
    operator: Uuid,
) -> (Uuid, Uuid) {
    let batch = Uuid::new_v4();
    let invoice = Uuid::new_v4();
    insert_fixture(db,
        "INSERT INTO digital_key_batches (tenant_id,id,received_at,recorded_by,source,location,pool,currency,unit_cost,fingerprint,quantity)
         VALUES ($1,$2,1,$3,'fixture','fixture','keys','USD',250,'fixture',1)",
        [tenant.into(), batch.into(), operator.into()],
    ).await;
    insert_fixture(db,
        "INSERT INTO digital_key_invoices (tenant_id,id,client_id,invoice_id,invoice_number,order_id,store_id,received_at)
         VALUES ($1,$2,$3,'invoice','invoice','order','store',1)",
        [tenant.into(), invoice.into(), Uuid::new_v4().into()],
    ).await;
    insert_fixture(db,
        "INSERT INTO digital_key_lines (tenant_id,invoice_id,line_id,pool,quantity) VALUES ($1,$2,'1','keys',1)",
        [tenant.into(), invoice.into()],
    ).await;
    insert_fixture(db,
        "INSERT INTO digital_key_units (tenant_id,id,batch_id,pool,fingerprint,key_id,nonce,ciphertext)
         VALUES ($1,$2,$3,'keys',$4,$4,'fixture','fixture')",
        [tenant.into(), Uuid::new_v4().into(), batch.into(), batch.to_string().into()],
    ).await;
    (batch, invoice)
}

#[tokio::test]
async fn posts_receipt_and_issue_through_tenant_rules_once() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .unwrap();
    verify_posting(db).await;
}

#[tokio::test]
#[ignore = "requires an empty, disposable PostgreSQL database"]
async fn postgres_posts_receipt_and_issue_through_tenant_rules_once() {
    let url = std::env::var("RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL")
        .expect("set RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL to an empty disposable database");
    let db = Database::connect(url).await.unwrap();
    assert_eq!(db.get_database_backend(), sea_orm::DbBackend::Postgres);
    verify_posting(db).await;
}

async fn verify_posting(db: DatabaseConnection) {
    let postgres = db.get_database_backend() == sea_orm::DbBackend::Postgres;
    db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY NOT NULL)")
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    for id in [tenant, other_tenant] {
        insert_fixture(&db, "INSERT INTO tenants (id) VALUES ($1)", [id.into()]).await;
    }
    for migration in DigitalKeyModule
        .migrations()
        .into_iter()
        .chain(AccountingModule.migrations())
    {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }
    let operator = Uuid::new_v4();
    let other_operator = Uuid::new_v4();
    let (batch, invoice) = pending_stock_fixture(&db, tenant, operator).await;
    let digital_key_only = ModuleRegistry::new().register(DigitalKeyModule);
    let both = ModuleRegistry::new()
        .register(DigitalKeyModule)
        .register(AccountingModule);
    let policy = Arc::new(TenantPolicy::new(true));
    let app = policy_router(&db, &both, policy.clone());
    let workspace = |permissions| {
        send(
            &app,
            tenant,
            operator,
            permissions,
            Request::get("/api/digital-keys/workspace"),
        )
    };
    let manager = || {
        vec![
            Permission::DIGITAL_KEYS_MANAGE,
            Permission::DIGITAL_KEY_SECRETS_READ,
            Permission::ACCOUNTING_MANAGE,
            Permission::FLEX_SCHEMAS_MANAGE,
            Permission::FLEX_ENTRIES_MANAGE,
        ]
    };
    let (status, access) = workspace(manager()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(access.as_object().unwrap().values().all(|v| v == true));
    let (_, reader) = workspace(vec![
        Permission::DIGITAL_KEYS_READ,
        Permission::ACCOUNTING_READ,
        Permission::FLEX_SCHEMAS_LIST,
        Permission::FLEX_ENTRIES_READ,
    ])
    .await;
    assert_eq!(reader["can_read_journal"], true);
    assert_eq!(reader["can_read_fields"], true);
    for key in [
        "can_edit_fields",
        "can_create_fields",
        "can_post",
        "can_decide",
        "can_receive",
        "can_reveal",
    ] {
        assert_eq!(reader[key], false);
    }
    policy.flex.store(false, Ordering::SeqCst);
    let (_, no_fields) = workspace(manager()).await;
    assert_eq!(no_fields["can_read_journal"], true);
    assert_eq!(no_fields["can_post"], true);
    assert_eq!(no_fields["can_read_fields"], false);
    policy.flex.store(true, Ordering::SeqCst);
    let grants = || {
        vec![
            Permission::DIGITAL_KEYS_EXECUTE,
            Permission::ACCOUNTING_UPDATE,
        ]
    };

    let explicitly_selected = ModuleRegistry::new()
        .register(DigitalKeyModule)
        .register(SelectedAccounting);
    let selected = posting_router(&db, &explicitly_selected, true);
    assert_eq!(
        post_stock(&selected, tenant, operator, grants(), "receive", batch).await,
        (
            StatusCode::OK,
            serde_json::json!({ "id": SELECTED_JOURNAL })
        )
    );

    let unavailable = posting_router(&db, &digital_key_only, false);
    let disabled = posting_router(&db, &both, false);
    assert_eq!(
        post_stock(&unavailable, tenant, operator, grants(), "receive", batch)
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        post_stock(&disabled, tenant, operator, grants(), "receive", batch)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post_stock(
            &app,
            tenant,
            operator,
            vec![Permission::DIGITAL_KEYS_EXECUTE],
            "receive",
            batch
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post_stock(&app, other_tenant, operator, grants(), "receive", batch)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post_stock(&app, tenant, operator, grants(), "receive", batch)
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    for (permissions, operation, document, expected) in [
        (
            vec![Permission::ACCOUNTING_UPDATE],
            "receive",
            batch,
            StatusCode::FORBIDDEN,
        ),
        (grants(), "issue", invoice, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(
            post_stock(&app, tenant, operator, permissions, operation, document)
                .await
                .0,
            expected,
        );
    }

    policy.accounting.store(false, Ordering::SeqCst);
    let inventory = || {
        send(
            &app,
            tenant,
            operator,
            vec![Permission::DIGITAL_KEYS_READ],
            Request::get("/api/digital-keys/units?pool=keys"),
        )
    };
    let (status, before) = inventory().await;
    assert_eq!(status, StatusCode::OK);
    assert!(before["units"][0]["sale"].is_null());
    assert_eq!(before["units"][0]["batch_id"], batch.to_string());
    let (status, _) = send(
        &app,
        tenant,
        operator,
        vec![Permission::DIGITAL_KEYS_EXECUTE],
        Request::post(format!("/api/digital-keys/invoices/{invoice}/approve")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, after) = inventory().await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after["units"][0]["sale"]["receipt_id"], invoice.to_string());
    assert_eq!(
        after["units"][0]["sale"]["approved_by"],
        operator.to_string()
    );
    assert_eq!(
        post_stock(&app, tenant, operator, grants(), "issue", invoice)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    policy.accounting.store(true, Ordering::SeqCst);
    assert_eq!(inventory().await.1, after);

    let journal = AccountingJournalService::new(db.clone());
    let context = |key: &str| {
        PortContext::new(tenant.to_string(), PortActor::service("fixture"), "en", key)
            .with_idempotency_key(key)
            .with_deadline(Duration::from_secs(2))
    };
    for (code, account_type) in [
        ("keys-stock", AccountType::Asset),
        ("vendor-payable", AccountType::Liability),
        ("keys-expense", AccountType::Expense),
    ] {
        journal
            .create_account(
                context(code),
                CreateAccountInput {
                    code: code.into(),
                    name: code.into(),
                    account_type,
                    currency_code: None,
                    track_party: None,
                    track_contract: None,
                    track_item: None,
                    track_warehouse: None,
                },
            )
            .await
            .unwrap();
    }
    for (operation, debit, credit) in [
        ("receive", "keys-stock", "vendor-payable"),
        ("issue", "keys-expense", "keys-stock"),
    ] {
        journal
            .create_posting_rule(
                context(operation),
                PostingRule {
                    document_type: "digital_key".into(),
                    operation_type: operation.into(),
                    debit_account_code: debit.into(),
                    credit_account_code: credit.into(),
                    description_template: None,
                },
            )
            .await
            .unwrap();
    }
    // Fail after the claim and journal sequence have been written. The
    // service must leave stock untouched and roll back all Accounting state.
    if postgres {
        db.execute_unprepared(
            "CREATE FUNCTION reject_digital_key_journal() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
                 RAISE EXCEPTION 'fixture journal write failure';
             END;
             $$;
             CREATE TRIGGER reject_digital_key_journal
             BEFORE INSERT ON accounting_journal_transactions
             FOR EACH ROW EXECUTE FUNCTION reject_digital_key_journal()",
        )
        .await
        .unwrap();
    } else {
        db.execute_unprepared(
            "CREATE TRIGGER reject_digital_key_journal
         BEFORE INSERT ON accounting_journal_transactions
         WHEN EXISTS (SELECT 1 FROM accounting_journal_receipts
             WHERE tenant_id = NEW.tenant_id AND journal_id = NEW.id)
         BEGIN SELECT RAISE(ABORT, 'fixture journal write failure'); END",
        )
        .await
        .unwrap();
    }
    assert_eq!(
        post_stock(&app, tenant, operator, grants(), "receive", batch)
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    for table in [
        "accounting_journal_receipts",
        "accounting_journal_sequences",
        "accounting_journal_transactions",
        "accounting_journal_postings",
    ] {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                format!("SELECT COUNT(*) AS count FROM {table} WHERE tenant_id = $1"),
                [tenant.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get_by::<i64, _>("count").unwrap(), 0, "{table}");
    }
    assert_eq!(inventory().await.1, after);
    let drop_trigger = if postgres {
        "DROP TRIGGER reject_digital_key_journal ON accounting_journal_transactions;
         DROP FUNCTION reject_digital_key_journal()"
    } else {
        "DROP TRIGGER reject_digital_key_journal"
    };
    db.execute_unprepared(drop_trigger).await.unwrap();

    for (operation, document, actor, debit, credit) in [
        ("receive", batch, operator, "keys-stock", "vendor-payable"),
        (
            "issue",
            invoice,
            other_operator,
            "keys-expense",
            "keys-stock",
        ),
    ] {
        let (status, receipt) = if postgres {
            let (first, parallel) = tokio::join!(
                post_stock(&app, tenant, actor, grants(), operation, document),
                post_stock(&app, tenant, actor, grants(), operation, document),
            );
            assert_eq!(
                first, parallel,
                "parallel posting must return one journal ID"
            );
            first
        } else {
            post_stock(&app, tenant, actor, grants(), operation, document).await
        };
        assert_eq!(status, StatusCode::OK);
        policy.accounting.store(false, Ordering::SeqCst);
        let (_, offline) = workspace(manager()).await;
        for key in [
            "can_read_journal",
            "can_read_fields",
            "can_post",
            "can_create_fields",
            "can_edit_fields",
        ] {
            assert_eq!(offline[key], false);
        }
        assert_eq!(offline["can_receive"], true);
        assert_eq!(offline["can_decide"], true);
        assert_eq!(
            post_stock(&app, tenant, actor, grants(), operation, document)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        policy.accounting.store(true, Ordering::SeqCst);
        assert_eq!(workspace(manager()).await.1, access);
        let replay = post_stock(&app, tenant, Uuid::new_v4(), grants(), operation, document).await;
        assert_eq!(replay, (StatusCode::OK, receipt.clone()));
        let id = Uuid::parse_str(receipt["id"].as_str().unwrap()).unwrap();
        let entry = journal.read_transaction(context("read"), id).await.unwrap();
        assert_eq!(entry.document_id, Some(document));
        assert_eq!(entry.initiated_by_user_id, Some(actor));
        assert_eq!(entry.postings.len(), 2);
        assert!(entry.postings.iter().any(|line| {
            line.account_code == debit && line.direction == PostingDirection::Debit
        }));
        assert!(entry.postings.iter().any(|line| {
            line.account_code == credit && line.direction == PostingDirection::Credit
        }));
        assert!(
            entry
                .postings
                .iter()
                .all(|line| line.amount_minor == 250 && line.currency_code == "USD")
        );
        let summary = journal
            .list_transactions(
                context("list"),
                JournalListQuery {
                    document_id: Some(document),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(summary.entries.len(), 1);
    }
    verify_line_financial_accounting(&db, &app, &journal, tenant, other_tenant, operator, invoice)
        .await;
    verify_chargeback_accounting(&db, &app, &journal, tenant, other_tenant, operator).await;
}

async fn verify_chargeback_accounting(
    db: &DatabaseConnection,
    app: &Router,
    journal: &AccountingJournalService,
    tenant: Uuid,
    other_tenant: Uuid,
    operator: Uuid,
) {
    let (_, invoice) = pending_stock_fixture(db, tenant, operator).await;
    let capture = Uuid::new_v4();
    let chargeback = Uuid::new_v4();
    insert_fixture(db,
        "INSERT INTO digital_key_financial_facts
          (tenant_id,id,client_id,invoice_id,line_id,kind,source_event,source_line,
           occurred_at,recorded_at,currency,amount_minor,quantity,charged_back_minor)
         SELECT tenant_id,$1,client_id,id,'1','capture','chargeback-payment','digital-line',1,2,'EUR',100,1,35
         FROM digital_key_invoices WHERE tenant_id=$2 AND id=$3",
        [capture.into(),tenant.into(),invoice.into()],
    ).await;
    let path = format!(
        "/api/digital-keys/invoices/{invoice}/financial-facts/{capture}/chargebacks/{chargeback}/post"
    );
    let post =
        |tenant, user, permissions| send(app, tenant, user, permissions, Request::post(&path));
    let grants = || {
        vec![
            Permission::DIGITAL_KEYS_EXECUTE,
            Permission::ACCOUNTING_UPDATE,
        ]
    };
    let actor = |key: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("digital_key"),
            "en",
            key,
        )
        .with_idempotency_key(key)
        .with_deadline(Duration::from_secs(5))
    };
    assert_eq!(
        post(tenant, operator, grants()).await.0,
        StatusCode::NOT_FOUND
    );
    insert_fixture(db,
        "INSERT INTO digital_key_chargebacks
          (tenant_id,id,client_id,capture_id,dispute_id,source_line,debited_at,recorded_at,currency,principal_minor)
         SELECT tenant_id,$1,client_id,id,'dispute-17','digital-line',3,4,'EUR',35
         FROM digital_key_financial_facts WHERE tenant_id=$2 AND id=$3",
        [chargeback.into(),tenant.into(),capture.into()],
    ).await;
    assert_eq!(
        post(other_tenant, operator, grants()).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post(tenant, operator, vec![Permission::DIGITAL_KEYS_EXECUTE])
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(tenant, operator, grants()).await.0,
        StatusCode::CONFLICT
    );
    let capture_result = send(
        app,
        tenant,
        operator,
        grants(),
        Request::post(format!(
            "/api/digital-keys/invoices/{invoice}/financial-facts/{capture}/post"
        )),
    )
    .await;
    assert_eq!(capture_result.0, StatusCode::OK);
    let capture_journal = Uuid::parse_str(capture_result.1["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        post(tenant, operator, grants()).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let search = || JournalListQuery {
        document_type: Some("digital_key_financial".into()),
        document_id: Some(chargeback),
        ..Default::default()
    };
    assert!(
        journal
            .list_transactions(actor("read"), search())
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    journal
        .create_posting_rule(
            actor("chargeback-rule"),
            PostingRule {
                document_type: "digital_key_financial".into(),
                operation_type: LINKED_CHARGEBACK_OPERATION.into(),
                debit_account_code: "digital-clearing".into(),
                credit_account_code: "payment-clearing".into(),
                description_template: None,
            },
        )
        .await
        .unwrap();
    let postgres = db.get_database_backend() == sea_orm::DbBackend::Postgres;
    let posted = if postgres {
        let (one, two) = tokio::join!(
            post(tenant, operator, grants()),
            post(tenant, operator, grants())
        );
        assert_eq!(one, two);
        one
    } else {
        post(tenant, operator, grants()).await
    };
    assert_eq!(posted.0, StatusCode::OK);
    let journal_id = Uuid::parse_str(posted.1["id"].as_str().unwrap()).unwrap();
    assert_eq!(post(tenant, Uuid::new_v4(), grants()).await, posted);
    let entry = journal
        .read_transaction(actor("read"), journal_id)
        .await
        .unwrap();
    assert_eq!(entry.chargeback_of_transaction_id, Some(capture_journal));
    assert_eq!(entry.refunds_transaction_id, None);
    assert_eq!(entry.initiated_by_user_id, Some(operator));
    assert!(!entry.is_storno);
    assert_eq!(entry.postings.len(), 2);
    assert!(
        entry
            .postings
            .iter()
            .all(|line| line.amount_minor == 35 && line.currency_code == "EUR")
    );
    assert_eq!(
        journal
            .list_transactions(actor("read"), search())
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    let (status, body) = send(
        app,
        tenant,
        operator,
        vec![Permission::ACCOUNTING_READ],
        Request::get(format!("/api/accounting/journal/{journal_id}")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["chargeback_of_transaction_id"],
        capture_journal.to_string()
    );
    for id in [capture_journal, journal_id] {
        assert_eq!(
            journal
                .post_storno_reversal(actor("blocked-storno"), id, None)
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Conflict
        );
    }

    // Exercise the Accounting port independently of Digital Keys intake:
    // neither sibling debit may reuse principal consumed by the other.
    let key = format!("digital_key_financial:capture:{capture}");
    let dispute = |id, minor| LinkedChargebackRequest {
        document_type: "digital_key_financial".into(),
        capture_document_id: capture,
        capture_posting_key: key.clone(),
        chargeback_document_id: id,
        currency_code: "EUR".into(),
        principal_minor: minor,
    };
    assert_eq!(
        journal
            .post_linked_chargeback(actor("changed-key"), dispute(chargeback, 35), None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let refund = journal.post_linked_refund(
        actor("racing-refund"),
        LinkedRefundRequest {
            document_type: "digital_key_financial".into(),
            capture_document_id: capture,
            capture_posting_key: key.clone(),
            refund_document_id: Uuid::new_v4(),
            currency_code: "EUR".into(),
            amount_minor: 40,
        },
        None,
    );
    let other_dispute = journal.post_linked_chargeback(
        actor("racing-chargeback"),
        dispute(Uuid::new_v4(), 40),
        None,
    );
    let (a, b) = if postgres {
        tokio::join!(refund, other_dispute)
    } else {
        (refund.await, other_dispute.await)
    };
    let conflict = match (a, b) {
        (Ok(_), Err(error)) | (Err(error), Ok(_)) => error,
        result => panic!("exactly one competing debit must fit: {result:?}"),
    };
    assert_eq!(conflict.kind, PortErrorKind::Conflict);
    assert_eq!(
        journal
            .post_linked_chargeback(actor("above-cap"), dispute(Uuid::new_v4(), 26), None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
}

async fn verify_line_financial_accounting(
    db: &DatabaseConnection,
    app: &Router,
    journal: &AccountingJournalService,
    tenant: Uuid,
    other_tenant: Uuid,
    operator: Uuid,
    invoice: Uuid,
) {
    let capture = Uuid::new_v4();
    let refund = Uuid::new_v4();
    insert_fixture(db,
        "INSERT INTO digital_key_financial_facts
          (tenant_id,id,client_id,invoice_id,line_id,kind,source_event,source_line,
           occurred_at,recorded_at,currency,amount_minor,quantity,refunded_minor)
         SELECT tenant_id,$1,client_id,id,'1','capture','capture-001','digital-line',1,2,'EUR',731,1,100
         FROM digital_key_invoices WHERE tenant_id=$2 AND id=$3",
        [capture.into(),tenant.into(),invoice.into()],
    ).await;
    insert_fixture(
        db,
        "INSERT INTO digital_key_financial_facts
          (tenant_id,id,client_id,invoice_id,line_id,kind,source_event,source_line,
           occurred_at,recorded_at,currency,amount_minor,capture_id)
         SELECT tenant_id,$1,client_id,id,'1','refund','refund-001','digital-line',2,3,'EUR',100,$2
         FROM digital_key_invoices WHERE tenant_id=$3 AND id=$4",
        [refund.into(), capture.into(), tenant.into(), invoice.into()],
    )
    .await;
    let post = |tenant, actor, invoice, fact, permissions| {
        send(
            app,
            tenant,
            actor,
            permissions,
            Request::post(format!(
                "/api/digital-keys/invoices/{invoice}/financial-facts/{fact}/post"
            )),
        )
    };
    let grants = || {
        vec![
            Permission::DIGITAL_KEYS_EXECUTE,
            Permission::ACCOUNTING_UPDATE,
        ]
    };
    assert_eq!(
        post(
            tenant,
            operator,
            invoice,
            capture,
            vec![Permission::DIGITAL_KEYS_EXECUTE]
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(
            tenant,
            operator,
            invoice,
            capture,
            vec![Permission::ACCOUNTING_UPDATE]
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(other_tenant, operator, invoice, capture, grants())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post(tenant, operator, Uuid::new_v4(), capture, grants())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post(tenant, operator, invoice, refund, grants()).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        post(tenant, operator, invoice, capture, grants()).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let context = |key: &str| {
        PortContext::new(tenant.to_string(), PortActor::service("fixture"), "en", key)
            .with_idempotency_key(key)
            .with_deadline(Duration::from_secs(5))
    };
    let query = || JournalListQuery {
        document_type: Some("digital_key_financial".into()),
        ..Default::default()
    };
    assert!(
        journal
            .list_transactions(context("read"), query())
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    for (code, account_type) in [
        ("payment-clearing", AccountType::Asset),
        ("digital-clearing", AccountType::Liability),
    ] {
        journal
            .create_account(
                context(code),
                CreateAccountInput {
                    code: code.into(),
                    name: code.into(),
                    account_type,
                    currency_code: None,
                    track_party: None,
                    track_contract: None,
                    track_item: None,
                    track_warehouse: None,
                },
            )
            .await
            .unwrap();
    }
    journal
        .create_posting_rule(
            context("digital-capture-rule"),
            PostingRule {
                document_type: "digital_key_financial".into(),
                operation_type: "capture".into(),
                debit_account_code: "payment-clearing".into(),
                credit_account_code: "digital-clearing".into(),
                description_template: None,
            },
        )
        .await
        .unwrap();
    let (status, body) = if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        let (one, two) = tokio::join!(
            post(tenant, operator, invoice, capture, grants()),
            post(tenant, operator, invoice, capture, grants())
        );
        assert_eq!(one, two);
        one
    } else {
        post(tenant, operator, invoice, capture, grants()).await
    };
    assert_eq!(status, StatusCode::OK);
    let journal_id = Uuid::parse_str(body["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        post(tenant, Uuid::new_v4(), invoice, capture, grants()).await,
        (status, body)
    );
    let entry = journal
        .read_transaction(context("read"), journal_id)
        .await
        .unwrap();
    assert_eq!(entry.document_id, Some(capture));
    assert_eq!(entry.initiated_by_user_id, Some(operator));
    assert_eq!(entry.postings.len(), 2);
    assert!(
        entry
            .postings
            .iter()
            .all(|line| line.amount_minor == 731 && line.currency_code == "EUR")
    );
    assert!(
        entry
            .postings
            .iter()
            .any(|line| line.account_code == "payment-clearing"
                && line.direction == PostingDirection::Debit)
    );
    assert!(
        entry
            .postings
            .iter()
            .any(|line| line.account_code == "digital-clearing"
                && line.direction == PostingDirection::Credit)
    );
    assert_eq!(
        journal
            .list_transactions(context("read"), query())
            .await
            .unwrap()
            .entries
            .len(),
        1
    );

    // The failed refund does not create a journal or consume its retry key.
    assert_eq!(
        post(tenant, operator, invoice, refund, grants()).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        journal
            .list_transactions(context("read"), query())
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    journal
        .create_posting_rule(
            context("digital-refund-rule"),
            PostingRule {
                document_type: "digital_key_financial".into(),
                operation_type: LINKED_REFUND_OPERATION.into(),
                debit_account_code: "digital-clearing".into(),
                credit_account_code: "payment-clearing".into(),
                description_template: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        post(
            tenant,
            operator,
            invoice,
            refund,
            vec![Permission::DIGITAL_KEYS_EXECUTE]
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(other_tenant, operator, invoice, refund, grants())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (refund_status, refund_body) = if db.get_database_backend() == sea_orm::DbBackend::Postgres
    {
        let (one, two) = tokio::join!(
            post(tenant, operator, invoice, refund, grants()),
            post(tenant, operator, invoice, refund, grants())
        );
        assert_eq!(one, two);
        one
    } else {
        post(tenant, operator, invoice, refund, grants()).await
    };
    assert_eq!(refund_status, StatusCode::OK);
    let refund_id = Uuid::parse_str(refund_body["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        post(tenant, Uuid::new_v4(), invoice, refund, grants()).await,
        (refund_status, refund_body)
    );
    let refund_entry = journal
        .read_transaction(context("read"), refund_id)
        .await
        .unwrap();
    let (read_status, read_body) = send(
        app,
        tenant,
        operator,
        vec![Permission::ACCOUNTING_READ],
        Request::get(format!("/api/accounting/journal/{refund_id}")),
    )
    .await;
    assert_eq!(read_status, StatusCode::OK);
    assert_eq!(read_body["refunds_transaction_id"], journal_id.to_string());
    assert_eq!(refund_entry.document_id, Some(refund));
    assert_eq!(refund_entry.refunds_transaction_id, Some(journal_id));
    assert_eq!(refund_entry.initiated_by_user_id, Some(operator));
    assert!(!refund_entry.is_storno);
    assert_eq!(refund_entry.postings.len(), 2);
    assert!(
        refund_entry
            .postings
            .iter()
            .all(|line| line.amount_minor == 100 && line.currency_code == "EUR")
    );
    assert!(
        refund_entry
            .postings
            .iter()
            .any(|line| line.account_code == "digital-clearing"
                && line.direction == PostingDirection::Debit)
    );
    for id in [journal_id, refund_id] {
        assert_eq!(
            journal
                .post_storno_reversal(context(&format!("storno-{id}")), id, None)
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Conflict
        );
    }

    verify_owner_refund_invariants(db, journal, tenant, other_tenant, capture, refund, entry).await;
    verify_settlement_accounting(
        db, app, journal, tenant, operator, invoice, capture, journal_id,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn verify_settlement_accounting(
    db: &DatabaseConnection,
    app: &Router,
    journal: &AccountingJournalService,
    tenant: Uuid,
    operator: Uuid,
    invoice: Uuid,
    capture: Uuid,
    capture_journal: Uuid,
) {
    let path =
        format!("/api/digital-keys/invoices/{invoice}/financial-facts/{capture}/settlement/post");
    let post = |user, permissions| send(app, tenant, user, permissions, Request::post(&path));
    let grants = || {
        vec![
            Permission::DIGITAL_KEYS_EXECUTE,
            Permission::ACCOUNTING_UPDATE,
        ]
    };
    let actor = |key: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("digital_key"),
            "en",
            key,
        )
        .with_idempotency_key(key)
        .with_deadline(Duration::from_secs(5))
    };
    assert_eq!(post(operator, grants()).await.0, StatusCode::NOT_FOUND);
    insert_fixture(
        db,
        "INSERT INTO digital_key_settlements
          (tenant_id,capture_id,client_id,payout_id,payout_line,settled_at,recorded_at,currency,
           gross_minor,net_minor,provider_fee_minor,marketplace_fee_minor)
         SELECT tenant_id,id,client_id,'payout-1','line-8',3,4,'EUR',731,685,30,16
         FROM digital_key_financial_facts WHERE tenant_id=$1 AND id=$2",
        [tenant.into(), capture.into()],
    )
    .await;
    assert_eq!(
        post(operator, vec![Permission::DIGITAL_KEYS_EXECUTE])
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(operator, vec![Permission::ACCOUNTING_UPDATE]).await.0,
        StatusCode::FORBIDDEN
    );
    let read = || JournalListQuery {
        document_type: Some("digital_key_financial".into()),
        document_id: Some(capture),
        ..Default::default()
    };
    assert_eq!(
        post(operator, grants()).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for code in ["bank", "provider-expense", "marketplace-expense"] {
        journal
            .create_account(
                actor(code),
                CreateAccountInput {
                    code: code.into(),
                    name: code.into(),
                    account_type: if code == "bank" {
                        AccountType::Asset
                    } else {
                        AccountType::Expense
                    },
                    currency_code: Some("EUR".into()),
                    track_party: None,
                    track_contract: None,
                    track_item: None,
                    track_warehouse: None,
                },
            )
            .await
            .unwrap();
    }
    let add_rule = |operation: &str, debit: &str| {
        journal.create_posting_rule(
            actor(operation),
            PostingRule {
                document_type: "digital_key_financial".into(),
                operation_type: operation.into(),
                debit_account_code: debit.into(),
                credit_account_code: "payment-clearing".into(),
                description_template: None,
            },
        )
    };
    add_rule(SETTLEMENT_NET_RULE, "bank").await.unwrap();
    add_rule(SETTLEMENT_PROVIDER_FEE_RULE, "provider-expense")
        .await
        .unwrap();
    // Reject a partially configured payout without committing the net or fee legs.
    assert_eq!(
        post(operator, grants()).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        journal
            .list_transactions(actor("read"), read())
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    add_rule(SETTLEMENT_MARKETPLACE_FEE_RULE, "marketplace-expense")
        .await
        .unwrap();
    let request = LinkedSettlementRequest {
        document_type: "digital_key_financial".into(),
        capture_document_id: capture,
        capture_posting_key: format!("digital_key_financial:capture:{capture}"),
        currency_code: "EUR".into(),
        gross_minor: 731,
        net_minor: 685,
        provider_fee_minor: 30,
        marketplace_fee_minor: 16,
    };
    assert_eq!(
        journal
            .post_linked_settlement(
                actor("wrong-gross"),
                LinkedSettlementRequest {
                    gross_minor: 730,
                    net_minor: 684,
                    ..request.clone()
                },
                None
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    assert_eq!(
        journal
            .post_linked_settlement(
                actor("missing-capture"),
                LinkedSettlementRequest {
                    capture_posting_key: "not-posted".into(),
                    ..request.clone()
                },
                None
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );

    let result = if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        let (one, two) = tokio::join!(post(operator, grants()), post(operator, grants()));
        assert_eq!(one, two);
        one
    } else {
        post(operator, grants()).await
    };
    assert_eq!(result.0, StatusCode::OK);
    let id = Uuid::parse_str(result.1["id"].as_str().unwrap()).unwrap();
    assert_eq!(post(Uuid::new_v4(), grants()).await, result);
    assert_eq!(
        journal
            .post_linked_settlement(actor("different-key"), request, None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let entry = journal.read_transaction(actor("read"), id).await.unwrap();
    assert_eq!(entry.settles_transaction_id, Some(capture_journal));
    assert_eq!(entry.initiated_by_user_id, Some(operator));
    assert!(!entry.is_storno);
    let (status, data) = send(
        app,
        tenant,
        operator,
        vec![Permission::ACCOUNTING_READ],
        Request::get(format!("/api/accounting/journal/{id}")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(data["settles_transaction_id"], capture_journal.to_string());
    let lines: Vec<_> = entry
        .postings
        .iter()
        .map(|line| {
            assert_eq!(line.currency_code, "EUR");
            (
                line.account_code.as_str(),
                line.amount_minor,
                line.direction,
            )
        })
        .collect();
    use PostingDirection::{Credit, Debit};
    assert_eq!(
        lines,
        [
            ("bank", 685, Debit),
            ("provider-expense", 30, Debit),
            ("marketplace-expense", 16, Debit),
            ("payment-clearing", 731, Credit),
        ]
    );
    assert_eq!(
        journal
            .list_transactions(actor("read"), read())
            .await
            .unwrap()
            .entries
            .len(),
        2
    );
    assert_eq!(
        journal
            .post_storno_reversal(actor("settlement-storno"), id, None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
}

async fn verify_owner_refund_invariants(
    db: &DatabaseConnection,
    journal: &AccountingJournalService,
    tenant: Uuid,
    other_tenant: Uuid,
    capture: Uuid,
    refund: Uuid,
    entry: rustok_accounting::JournalTransactionResponse,
) {
    // Digital Keys intake is not the only guard against overspending a capture.
    let journal_id = entry.id;
    let query = || JournalListQuery {
        document_type: Some("digital_key_financial".into()),
        ..Default::default()
    };
    let caller = |tenant: Uuid, actor: &str, key: &str| {
        PortContext::new(tenant.to_string(), PortActor::service(actor), "en", key)
            .with_idempotency_key(key)
            .with_deadline(Duration::from_secs(5))
    };
    let request = |amount_minor| LinkedRefundRequest {
        document_type: "digital_key_financial".into(),
        capture_document_id: capture,
        capture_posting_key: format!("digital_key_financial:capture:{capture}"),
        refund_document_id: Uuid::new_v4(),
        currency_code: "EUR".into(),
        amount_minor,
    };
    for (tenant_id, actor) in [(other_tenant, "digital_key"), (tenant, "another_service")] {
        assert_eq!(
            journal
                .post_linked_refund(caller(tenant_id, actor, "isolated"), request(1), None)
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Conflict
        );
    }
    let mut wrong_currency = request(1);
    wrong_currency.currency_code = "USD".into();
    assert_eq!(
        journal
            .post_linked_refund(
                caller(tenant, "digital_key", "currency"),
                wrong_currency,
                None
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    let mut duplicate = request(1);
    duplicate.refund_document_id = refund;
    assert_eq!(
        journal
            .post_linked_refund(caller(tenant, "digital_key", "new-key"), duplicate, None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let a = journal.post_linked_refund(
        caller(tenant, "digital_key", "competing-a"),
        request(400),
        None,
    );
    let b = journal.post_linked_refund(
        caller(tenant, "digital_key", "competing-b"),
        request(400),
        None,
    );
    let (a, b) = if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        tokio::join!(a, b)
    } else {
        (a.await, b.await)
    };
    let (Ok(second), Err(over_limit)) = (if a.is_ok() { (a, b) } else { (b, a) }) else {
        panic!("one refund must succeed and only one");
    };
    assert_eq!(over_limit.kind, PortErrorKind::Conflict);
    let second = journal
        .read_transaction(caller(tenant, "fixture", "read"), second)
        .await
        .unwrap();
    assert_eq!(second.refunds_transaction_id, Some(journal_id));
    let last = request(231);
    let confirm = caller(tenant, "digital_key", "last");
    let last_id = journal
        .post_linked_refund(confirm.clone(), last.clone(), None)
        .await
        .unwrap();
    assert_eq!(
        journal
            .post_linked_refund(confirm.clone(), last.clone(), None)
            .await
            .unwrap(),
        last_id
    );
    assert_eq!(
        journal
            .post_linked_refund(
                confirm,
                LinkedRefundRequest {
                    amount_minor: 230,
                    ..last
                },
                None
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    assert_eq!(
        journal
            .post_linked_refund(caller(tenant, "digital_key", "over"), request(1), None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    assert_eq!(
        journal
            .read_transaction(caller(tenant, "fixture", "read"), journal_id)
            .await
            .unwrap(),
        entry
    );
    assert_eq!(
        journal
            .list_transactions(caller(tenant, "fixture", "read"), query())
            .await
            .unwrap()
            .entries
            .len(),
        4
    );

    // Check the opposite conflict ordering: an already-reversed capture
    // cannot acquire its first linked refund.
    let reversed_capture = Uuid::new_v4();
    let reversed_key = format!("digital_key_financial:capture:{reversed_capture}");
    let reversed = journal
        .post_document(
            caller(tenant, "digital_key", &reversed_key),
            PostingRuleRequest {
                document_type: "digital_key_financial".into(),
                operation_type: "capture".into(),
                document_id: reversed_capture,
                amounts: vec![PostingRuleAmount {
                    amount_minor: 20,
                    currency_code: "EUR".into(),
                    party_id: None,
                    contract_id: None,
                    item_id: None,
                    warehouse_id: None,
                }],
            },
            None,
        )
        .await
        .unwrap();
    journal
        .post_storno_reversal(
            caller(tenant, "fixture", "reverse-first"),
            reversed.id,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        journal
            .post_linked_refund(
                caller(tenant, "digital_key", "refund-after-storno"),
                LinkedRefundRequest {
                    capture_document_id: reversed_capture,
                    capture_posting_key: reversed_key,
                    ..request(5)
                },
                None,
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
}

struct AutoStockSettings(AtomicBool);

impl AutoStockSettings {
    fn snapshot(&self) -> rustok_api::StaticModuleSettingsSnapshot {
        rustok_api::StaticModuleSettingsSnapshot {
            enabled: None,
            settings: serde_json::json!({"auto_post_stock": self.0.load(Ordering::SeqCst)}),
        }
    }
}

#[async_trait::async_trait]
impl rustok_api::StaticModuleSettingsReader for AutoStockSettings {
    async fn settings(
        &self,
        _: Uuid,
        slug: &str,
    ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, PortError> {
        assert_eq!(slug, "digital_key");
        Ok(Some(self.snapshot()))
    }
}

#[async_trait::async_trait]
impl rustok_api::StaticModuleSettingsTransactionReader for AutoStockSettings {
    async fn settings_in_tx(
        &self,
        _: &sea_orm::DatabaseTransaction,
        _: Uuid,
        slug: &str,
    ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, PortError> {
        assert_eq!(slug, "digital_key");
        Ok(Some(self.snapshot()))
    }
}

#[tokio::test]
async fn auto_stock_posting_holds_and_replays_committed_manual_journal() {
    verify_auto_posting(Database::connect("sqlite::memory:").await.unwrap()).await;
}

#[tokio::test]
#[ignore = "requires an empty, disposable PostgreSQL database"]
async fn postgres_auto_stock_posting_holds_and_replays_committed_manual_journal() {
    let url = std::env::var("RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL")
        .expect("set RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL to an empty disposable database");
    let db = Database::connect(url).await.unwrap();
    assert_eq!(db.get_database_backend(), sea_orm::DbBackend::Postgres);
    verify_auto_posting(db).await;
}

async fn verify_auto_posting(db: DatabaseConnection) {
    use rustok_runtime::{ModuleWorkRegistrations, ModuleWorkScheduler};
    let tenant = Uuid::new_v4();
    let operator = Uuid::new_v4();
    db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY NOT NULL)")
        .await
        .unwrap();
    insert_fixture(&db, "INSERT INTO tenants (id) VALUES ($1)", [tenant.into()]).await;
    for migration in DigitalKeyModule
        .migrations()
        .into_iter()
        .chain(AccountingModule.migrations())
    {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }
    let registry = ModuleRegistry::new()
        .register(DigitalKeyModule)
        .register(AccountingModule);
    let policy = Arc::new(TenantPolicy::new(false));
    let settings = Arc::new(AutoStockSettings(AtomicBool::new(false)));
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(SharedModuleEffectivePolicyReader(policy.clone()))
        .with_shared_value(rustok_api::SharedStaticModuleSettingsReader(
            settings.clone(),
        ))
        .with_shared_value(rustok_api::SharedStaticModuleSettingsTransactionReader(
            settings.clone(),
        ));
    let extensions = build_runtime_extensions(&registry).unwrap();
    let workers = extensions.get::<ModuleWorkRegistrations>().unwrap().clone();
    let host = extensions.apply_to_host_runtime(host);
    let app = axum_router(&host).unwrap();
    let approve = |id| {
        send(
            &app,
            tenant,
            operator,
            vec![Permission::DIGITAL_KEYS_EXECUTE],
            Request::post(format!("/api/digital-keys/invoices/{id}/approve")),
        )
    };
    let scheduler = ModuleWorkScheduler::new();
    workers.register_all(&host, &scheduler).await.unwrap();

    let (_, old_invoice) = pending_stock_fixture(&db, tenant, operator).await;
    assert_eq!(approve(old_invoice).await.0, StatusCode::OK);
    settings.0.store(true, Ordering::SeqCst);
    assert_eq!(approve(old_invoice).await.0, StatusCode::OK);
    assert_eq!(
        scheduler.run_once().await.unwrap(),
        0,
        "opt-in and old request replay must not backfill"
    );

    let (_, invoice) = pending_stock_fixture(&db, tenant, operator).await;
    assert_eq!(
        approve(invoice).await.0,
        StatusCode::OK,
        "Accounting disabled must not block stock"
    );
    assert_eq!(scheduler.run_once().await.unwrap(), 1);
    let queued = || {
        db.query_one_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "SELECT last_outcome,terminal,journal_id,initiated_by FROM digital_key_posting_queue WHERE tenant_id=$1 AND document_id=$2",
        [tenant.into(),invoice.into()],
    ))
    };
    let due = || {
        db.execute_unprepared("UPDATE digital_key_posting_queue SET due_at=0 WHERE terminal=FALSE")
    };
    let row = queued().await.unwrap().unwrap();
    assert_eq!(
        row.try_get_by::<String, _>("last_outcome").unwrap(),
        "held_by_policy"
    );
    assert_eq!(row.try_get_by::<Uuid, _>("initiated_by").unwrap(), operator);
    assert!(!row.try_get_by::<bool, _>("terminal").unwrap());

    policy.accounting.store(true, Ordering::SeqCst);
    due().await.unwrap();
    assert_eq!(scheduler.run_once().await.unwrap(), 1);
    assert_eq!(
        queued()
            .await
            .unwrap()
            .unwrap()
            .try_get_by::<String, _>("last_outcome")
            .unwrap(),
        "rule_unavailable"
    );

    let journal = AccountingJournalService::new(db.clone());
    let context = |key| {
        PortContext::new(tenant.to_string(), PortActor::service("fixture"), "en", key)
            .with_idempotency_key(key)
            .with_deadline(Duration::from_secs(5))
    };
    for (code, account_type) in [
        ("stock", AccountType::Asset),
        ("expense", AccountType::Expense),
        ("payable", AccountType::Liability),
    ] {
        journal
            .create_account(
                context(code),
                CreateAccountInput {
                    code: code.into(),
                    name: code.into(),
                    account_type,
                    currency_code: None,
                    track_party: None,
                    track_contract: None,
                    track_item: None,
                    track_warehouse: None,
                },
            )
            .await
            .unwrap();
    }
    journal
        .create_posting_rule(
            context("issue-rule"),
            PostingRule {
                document_type: "digital_key".into(),
                operation_type: "issue".into(),
                debit_account_code: "expense".into(),
                credit_account_code: "stock".into(),
                description_template: None,
            },
        )
        .await
        .unwrap();

    let manual_actor = Uuid::new_v4();
    let (status, manual) = post_stock(
        &app,
        tenant,
        manual_actor,
        vec![
            Permission::DIGITAL_KEYS_EXECUTE,
            Permission::ACCOUNTING_UPDATE,
        ],
        "issue",
        invoice,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    due().await.unwrap();
    assert_eq!(scheduler.run_once().await.unwrap(), 1);
    let manual_id = Uuid::parse_str(manual["id"].as_str().unwrap()).unwrap();
    let row = queued().await.unwrap().unwrap();
    assert!(row.try_get_by::<bool, _>("terminal").unwrap());
    assert_eq!(row.try_get_by::<Uuid, _>("journal_id").unwrap(), manual_id);
    assert_eq!(
        journal
            .read_transaction(context("read"), manual_id)
            .await
            .unwrap()
            .initiated_by_user_id,
        Some(manual_actor)
    );

    let status = |id, permissions| {
        send(
            &app,
            tenant,
            operator,
            permissions,
            Request::get(format!("/api/digital-keys/accounting/issue/{id}")),
        )
    };
    let read = || vec![Permission::DIGITAL_KEYS_READ, Permission::ACCOUNTING_READ];
    assert_eq!(
        status(invoice, read()).await,
        (
            StatusCode::OK,
            serde_json::json!({
                "state": "posted", "journal_id": manual_id, "reason": null
            })
        )
    );
    assert_eq!(
        status(invoice, vec![Permission::DIGITAL_KEYS_READ]).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(status(old_invoice, read()).await.0, StatusCode::NOT_FOUND);

    let (second_batch, second) = pending_stock_fixture(&db, tenant, operator).await;
    insert_fixture(
        &db,
        "INSERT INTO digital_key_posting_queue (id,tenant_id,operation,document_id,due_at)
         VALUES ($1,$2,'receive',$3,$4)",
        [
            Uuid::new_v4().into(),
            tenant.into(),
            second_batch.into(),
            i64::MAX.into(),
        ],
    )
    .await;
    assert_eq!(approve(second).await.0, StatusCode::OK);
    assert_eq!(scheduler.run_once().await.unwrap(), 1);
    assert_eq!(status(second, read()).await.1["reason"], "receipt_pending");
    journal
        .create_posting_rule(
            context("receive-rule"),
            PostingRule {
                document_type: "digital_key".into(),
                operation_type: "receive".into(),
                debit_account_code: "stock".into(),
                credit_account_code: "payable".into(),
                description_template: None,
            },
        )
        .await
        .unwrap();
    db.execute_unprepared(
        "UPDATE digital_key_posting_queue SET due_at=0 WHERE operation='receive'",
    )
    .await
    .unwrap();
    assert_eq!(scheduler.run_once().await.unwrap(), 1);
    due().await.unwrap();
    let (one, two) = tokio::join!(scheduler.run_once(), scheduler.run_once());
    assert_eq!(
        one.unwrap() + two.unwrap(),
        1,
        "one due row must have one lease"
    );
    let entries = journal
        .list_transactions(
            context("read"),
            JournalListQuery {
                document_type: Some("digital_key".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .entries;
    assert_eq!(entries.len(), 3);
    let automated = entries
        .iter()
        .find(|row| row.document_id == Some(second))
        .unwrap();
    assert_eq!(automated.initiated_by_user_id, Some(operator));

    // Simulate process loss after Accounting commits but before the work acknowledgment.
    insert_fixture(&db,
        "UPDATE digital_key_posting_queue SET terminal=FALSE,journal_id=NULL,due_at=0,lease_token=$1,lease_until=0 WHERE tenant_id=$2 AND document_id=$3",
        [Uuid::new_v4().into(),tenant.into(),second.into()]).await;
    assert_eq!(scheduler.run_once().await.unwrap(), 1);
    let (status, replay) = post_stock(
        &app,
        tenant,
        manual_actor,
        vec![
            Permission::DIGITAL_KEYS_EXECUTE,
            Permission::ACCOUNTING_UPDATE,
        ],
        "issue",
        second,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay["id"], automated.id.to_string());
    assert_eq!(scheduler.run_once().await.unwrap(), 0);
}
