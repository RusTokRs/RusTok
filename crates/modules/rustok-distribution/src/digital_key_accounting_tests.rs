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
    AccountType, AccountingJournalService, AccountingModule, CreateAccountInput, JournalListQuery,
    PostingDirection, PostingRule,
};
use rustok_api::{
    HostRuntimeContext, ModuleEffectivePolicyDecisionView, ModuleEffectivePolicySelectionSource,
    ModuleEffectivePolicyView, Permission, PortActor, PortContext,
    context::{
        AuthContext, AuthContextExtension, AuthPrincipalContext, AuthPrincipalContextExtension,
        AuthPrincipalKind, TenantContext, TenantContextExtension,
    },
    module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_core::{MigrationSource, ModuleRegistry};
use rustok_digital_key::{
    DigitalKeyModule, controllers::axum_router, integrations::DocumentPostingProvider,
};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement, Value};
use sea_orm_migration::SchemaManager;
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
    axum_router(&host).unwrap()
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
         VALUES ($1,$2,$3,'keys','fixture','fixture','fixture','fixture')",
        [tenant.into(), Uuid::new_v4().into(), batch.into()],
    ).await;
    (batch, invoice)
}

#[tokio::test]
async fn posts_receipt_and_issue_through_tenant_rules_once() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .unwrap();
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

    let journal = AccountingJournalService::new(db);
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
        let (status, receipt) =
            post_stock(&app, tenant, actor, grants(), operation, document).await;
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
}
