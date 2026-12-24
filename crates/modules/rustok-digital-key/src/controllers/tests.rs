use axum::{
    body::Body,
    http::{Request, Response},
};
use rustok_api::{
    ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyView,
    context::{
        AuthContextExtension, AuthPrincipalContextExtension, AuthPrincipalKind,
        TenantContextExtension,
    },
    module_policy::{ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError},
};
use rustok_test_utils::{
    calls::{CallRecorder, ExpectedCalls},
    response::axum::collect,
};
use sea_orm::{ConnectionTrait, Database, Statement};
use sea_orm_migration::SchemaManager;
use tower::ServiceExt;

use crate::{
    DigitalKeyModule,
    dto::{ImportFormat, ImportQuery},
};

use super::*;

struct ActivePolicy;

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for ActivePolicy {
    async fn resolve(
        &self,
        _: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        Ok(ModuleEffectivePolicyView {
            policy_revision: "test".into(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "digital_key".into(),
                enabled: true,
                selection_source: rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                policy_revision: "test".into(),
                denial_reasons: vec![],
            }],
        })
    }
}

struct TestBridge {
    app: Router,
    tenant: Uuid,
    client: Uuid,
    other_client: Uuid,
}

impl TestBridge {
    async fn request(&self, client: Uuid, path: &str, body: &'static str) -> Response<Body> {
        self.request_with_financial_scope(client, path, body, false, false)
            .await
    }

    async fn request_with_financial_scope(
        &self,
        client: Uuid,
        path: &str,
        body: &'static str,
        grant: bool,
        scope: bool,
    ) -> Response<Body> {
        let mut permissions = vec![
            Permission::DIGITAL_KEYS_CREATE,
            Permission::DIGITAL_KEYS_READ,
            Permission::DIGITAL_KEYS_RESOLVE,
        ];
        let mut scopes = vec![
            "digital_keys:create".into(),
            "digital_keys:read".into(),
            "digital_keys:resolve".into(),
        ];
        if grant {
            permissions.push(Permission::DIGITAL_KEYS_UPDATE);
        }
        if scope {
            scopes.push("digital_keys:update".into());
        }
        let request = Request::post(path)
            .header(header::AUTHORIZATION, "Bearer test")
            .header(header::CONTENT_TYPE, "application/json")
            .extension(TenantContextExtension(TenantContext {
                id: self.tenant,
                name: "Test".into(),
                slug: "test".into(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: "en".into(),
                is_active: true,
            }))
            .extension(AuthContextExtension(AuthContext {
                user_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                tenant_id: self.tenant,
                permissions,
                scopes,
                client_id: Some(client),
                grant_type: "client_credentials".into(),
            }))
            .extension(AuthPrincipalContextExtension(AuthPrincipalContext::new(
                AuthPrincipalKind::Service,
            )))
            .body(Body::from(body))
            .unwrap();
        self.app.clone().oneshot(request).await.unwrap()
    }
}

type AccountingCall = (
    rustok_api::PortContext,
    rustok_accounting_ports::PostingRuleRequest,
    Option<Uuid>,
);

struct ExpectedAccounting {
    calls: CallRecorder<AccountingCall, Result<Uuid, rustok_api::PortError>>,
}

#[async_trait::async_trait]
impl rustok_accounting_ports::AccountingDocumentPostingPort for ExpectedAccounting {
    async fn post_document(
        &self,
        context: rustok_api::PortContext,
        request: rustok_accounting_ports::PostingRuleRequest,
        initiated_by: Option<Uuid>,
    ) -> Result<Uuid, rustok_api::PortError> {
        self.calls
            .take(&(context, request, initiated_by))
            .map_err(|error| {
                rustok_api::PortError::validation("test.unexpected_call", error.to_string())
            })?
    }

    async fn post_linked_refund(
        &self,
        _: rustok_api::PortContext,
        _: rustok_accounting_ports::LinkedRefundRequest,
        _: Option<Uuid>,
    ) -> Result<Uuid, rustok_api::PortError> {
        Err(rustok_api::PortError::validation(
            "test.unexpected_call",
            self.calls.reject().to_string(),
        ))
    }

    async fn post_linked_chargeback(
        &self,
        _: rustok_api::PortContext,
        _: rustok_accounting_ports::LinkedChargebackRequest,
        _: Option<Uuid>,
    ) -> Result<Uuid, rustok_api::PortError> {
        Err(rustok_api::PortError::validation(
            "test.unexpected_call",
            self.calls.reject().to_string(),
        ))
    }

    async fn post_linked_settlement(
        &self,
        _: rustok_api::PortContext,
        _: rustok_accounting_ports::LinkedSettlementRequest,
        _: Option<Uuid>,
    ) -> Result<Uuid, rustok_api::PortError> {
        Err(rustok_api::PortError::validation(
            "test.unexpected_call",
            self.calls.reject().to_string(),
        ))
    }
}

async fn json_response(
    operation: &'static str,
    response: Response<Body>,
    limit: usize,
) -> serde_json::Value {
    collect(operation, StatusCode::OK, response, limit)
        .await
        .unwrap()
        .check()
        .json()
        .unwrap()
}

#[tokio::test]
async fn bridge_router_bounds_receipt_and_delivery_to_the_authenticated_oauth_client() {
    use rustok_core::MigrationSource;
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .unwrap();
    db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY NOT NULL)")
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenants (id) VALUES ($1)",
        [tenant.into()],
    ))
    .await
    .unwrap();
    let other_tenant = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenants (id) VALUES ($1)",
        [other_tenant.into()],
    ))
    .await
    .unwrap();
    for migration in DigitalKeyModule.migrations() {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }
    let vault = Vault::new(db, Some(Crypto::for_test()));
    vault
        .import(
            tenant,
            Uuid::new_v4(),
            ImportQuery {
                id: Uuid::new_v4(),
                format: ImportFormat::Csv,
                source: "fixture".into(),
                pool: "POOL".into(),
                location: "test".into(),
                currency: "USD".into(),
                unit_cost: "1".into(),
            },
            b"product_key\nDEMO-KEY-001\n".as_slice(),
        )
        .await
        .unwrap();
    let client = Uuid::new_v4();
    let other_client = Uuid::new_v4();
    let stores = [(client, "EMPTY"), (other_client, "OTHER")]
        .into_iter()
        .map(|(client, empty_pool)| {
            (
                client,
                StoreBinding {
                    store_id: "1".into(),
                    sales_channel: None,
                    pools: BTreeSet::from(["POOL".into(), empty_pool.into()]),
                    issue_on_delivery: true,
                },
            )
        })
        .collect();
    let bridge = TestBridge {
        app: router(HttpState {
            vault: vault.clone(),
            policy: Some(SharedModuleEffectivePolicyReader(Arc::new(ActivePolicy))),
            stores: Arc::new(stores),
            accounting: None,
        }),
        tenant,
        client,
        other_client,
    };
    let invoice = bridge.request(bridge.client, "/api/digital-keys/invoices",
        r#"{"store_id":"1","invoice_id":"financial","invoice_number":"F100","order_id":"O-F","paid_at":1000,"lines":[{"line_id":"A","pool":"POOL","quantity":1}]}"#).await;
    assert_eq!(invoice.status(), StatusCode::OK);
    let invoice: serde_json::Value = json_response("digital keys response", invoice, 1024).await;
    let path = format!(
        "/api/digital-keys/invoices/{}/financial-facts",
        invoice["id"].as_str().unwrap()
    );
    let capture = r#"{"kind":"capture","line_id":"A","source_event":"payment-100","source_line":"item-A","occurred_at":1000,"currency":"USD","amount_minor":1000,"quantity":1}"#;
    for (client, grant, scope, expected) in [
        (bridge.client, false, false, StatusCode::FORBIDDEN),
        (bridge.client, true, false, StatusCode::FORBIDDEN),
        (bridge.client, false, true, StatusCode::FORBIDDEN),
        (bridge.other_client, true, true, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(
            bridge
                .request_with_financial_scope(client, &path, capture, grant, scope)
                .await
                .status(),
            expected
        );
    }
    let accepted = bridge
        .request_with_financial_scope(bridge.client, &path, capture, true, true)
        .await;
    assert_eq!(accepted.status(), StatusCode::OK);
    let fact: serde_json::Value = json_response("digital keys response", accepted, 1024).await;
    // The Accounting provider is injected only at the actual published port.
    // Retry after an ambiguous provider timeout must retain the exact operation
    // identity and payload. This proves call shape, not a committed journal.
    let invoice_id = Uuid::parse_str(invoice["id"].as_str().unwrap()).unwrap();
    let fact_id = Uuid::parse_str(fact["id"].as_str().unwrap()).unwrap();
    let actor = Uuid::new_v4();
    let journal_id = Uuid::new_v4();
    let operation_key = format!("digital_key_financial:capture:{fact_id}");
    let context = rustok_api::PortContext::new(
        tenant.to_string(),
        rustok_api::PortActor::service("digital_key"),
        "en",
        &operation_key,
    )
    .with_idempotency_key(operation_key)
    .with_deadline(std::time::Duration::from_secs(5));
    let request = rustok_accounting_ports::PostingRuleRequest {
        document_type: "digital_key_financial".into(),
        operation_type: "capture".into(),
        document_id: fact_id,
        amounts: vec![rustok_accounting_ports::PostingRuleAmount {
            amount_minor: 1000,
            currency_code: "USD".into(),
            party_id: None,
            contract_id: None,
            item_id: None,
            warehouse_id: None,
        }],
    };
    let input = (context, request, Some(actor));
    let expected = ExpectedCalls::new(
        "Digital Keys Accounting capture",
        [
            (
                input.clone(),
                Err(rustok_api::PortError::timeout(
                    "test.timeout",
                    "synthetic timeout",
                )),
            ),
            (input, Ok(journal_id)),
        ],
    );
    let accounting = ExpectedAccounting {
        calls: expected.recorder(),
    };
    let first = vault
        .post_financial_fact_to_accounting(&accounting, tenant, invoice_id, fact_id, actor, "en")
        .await;
    assert!(
        matches!(first, Err(AccountingPostingError::Owner(error)) if error.kind == rustok_api::PortErrorKind::Timeout)
    );
    let replay = vault
        .post_financial_fact_to_accounting(&accounting, tenant, invoice_id, fact_id, actor, "en")
        .await;
    assert!(matches!(replay, Ok(id) if id == journal_id));
    expected.finish().unwrap();

    let fact_path = format!("{path}/{}", fact["id"].as_str().unwrap());
    let settlement_path = format!("{fact_path}/settlement");
    let settlement = r#"{"payout_id":"payout-25","payout_line":"row-1","settled_at":2000,"currency":"USD","gross_minor":1000,"provider_fee_minor":20,"marketplace_fee_minor":30,"net_minor":950}"#;
    for (client, grant, scope, expected) in [
        (bridge.client, true, false, StatusCode::FORBIDDEN),
        (bridge.client, false, true, StatusCode::FORBIDDEN),
        (bridge.other_client, true, true, StatusCode::NOT_FOUND),
        (bridge.client, true, true, StatusCode::OK),
        (bridge.client, true, true, StatusCode::OK),
    ] {
        let response = bridge
            .request_with_financial_scope(client, &settlement_path, settlement, grant, scope)
            .await;
        assert_eq!(response.status(), expected);
        if expected == StatusCode::OK {
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let body: serde_json::Value =
                json_response("digital keys response", response, 2048).await;
            assert_eq!(body["capture_id"], fact["id"]);
            assert_eq!(body["net_minor"], 950);
        }
    }
    let chargebacks_path = format!("{fact_path}/chargebacks");
    let chargeback = r#"{"dispute_id":"dispute-17","source_line":"row-1","debited_at":2500,"currency":"USD","principal_minor":200}"#;
    for (client, grant, scope, expected) in [
        (bridge.client, true, false, StatusCode::FORBIDDEN),
        (bridge.client, false, true, StatusCode::FORBIDDEN),
        (bridge.other_client, true, true, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(
            bridge
                .request_with_financial_scope(client, &chargebacks_path, chargeback, grant, scope)
                .await
                .status(),
            expected
        );
    }
    let response = bridge
        .request_with_financial_scope(bridge.client, &chargebacks_path, chargeback, true, true)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let chargeback: serde_json::Value =
        json_response("digital keys response", response, 2048).await;
    let chargeback_path = format!("{chargebacks_path}/{}", chargeback["id"].as_str().unwrap());
    let recoveries_path = format!("{chargeback_path}/recoveries");
    let recovery = r#"{"source_event":"credit-15","source_line":"row-1","credited_at":2800,"currency":"USD","principal_minor":80}"#;
    for (client, grant, scope, expected) in [
        (bridge.client, true, false, StatusCode::FORBIDDEN),
        (bridge.other_client, true, true, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(
            bridge
                .request_with_financial_scope(client, &recoveries_path, recovery, grant, scope)
                .await
                .status(),
            expected
        );
    }
    let outcome_only = r#"{"outcome":"won","dispute_id":"dispute-17"}"#;
    assert_eq!(
        bridge
            .request_with_financial_scope(bridge.client, &recoveries_path, outcome_only, true, true)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let response = bridge
        .request_with_financial_scope(bridge.client, &recoveries_path, recovery, true, true)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let recovery: serde_json::Value = json_response("digital keys response", response, 2048).await;
    let recovery_path = format!("{recoveries_path}/{}", recovery["id"].as_str().unwrap());
    for (path, field, value, permissions, expected) in [
        (
            &recovery_path,
            "principal_minor",
            80,
            vec![Permission::DIGITAL_KEYS_READ],
            StatusCode::FORBIDDEN,
        ),
        (
            &recovery_path,
            "principal_minor",
            80,
            vec![Permission::DIGITAL_KEYS_READ, Permission::ACCOUNTING_READ],
            StatusCode::OK,
        ),
        (
            &chargeback_path,
            "principal_minor",
            200,
            vec![Permission::DIGITAL_KEYS_READ],
            StatusCode::FORBIDDEN,
        ),
        (
            &chargeback_path,
            "principal_minor",
            200,
            vec![Permission::DIGITAL_KEYS_READ, Permission::ACCOUNTING_READ],
            StatusCode::OK,
        ),
        (
            &settlement_path,
            "net_minor",
            950,
            vec![Permission::DIGITAL_KEYS_READ],
            StatusCode::FORBIDDEN,
        ),
        (
            &settlement_path,
            "net_minor",
            950,
            vec![Permission::DIGITAL_KEYS_READ, Permission::ACCOUNTING_READ],
            StatusCode::OK,
        ),
        (
            &fact_path,
            "amount_minor",
            1000,
            vec![Permission::DIGITAL_KEYS_READ],
            StatusCode::FORBIDDEN,
        ),
        (
            &fact_path,
            "amount_minor",
            1000,
            vec![Permission::DIGITAL_KEYS_READ, Permission::ACCOUNTING_READ],
            StatusCode::OK,
        ),
    ] {
        let req = Request::get(path)
            .header(header::AUTHORIZATION, "Bearer fixture")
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
                user_id: Uuid::new_v4(),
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
        let response = bridge.app.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), expected);
        if expected == StatusCode::OK {
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let body: serde_json::Value =
                json_response("digital keys response", response, 2048).await;
            assert_eq!(body[field], value);
            if field == "amount_minor" {
                assert_eq!(body["line_id"], "A");
                assert_eq!(body["charged_back_minor"], 200);
            } else {
                assert_eq!(body["capture_id"], fact["id"]);
            }
        }
    }

    let availability = "/api/digital-keys/availability";
    for (app, request, expected) in [
        (client, "{}", serde_json::json!({"POOL": 1, "EMPTY": 0})),
        (
            other_client,
            "{}",
            serde_json::json!({"POOL": 1, "OTHER": 0}),
        ),
        (
            client,
            r#"{"pools":["POOL"]}"#,
            serde_json::json!({"POOL": 1}),
        ),
    ] {
        let response = bridge.request(app, availability, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = json_response("digital keys response", response, 1024).await;
        assert_eq!(body, expected);
    }
    for request in [r#"{"pools":["OTHER"]}"#, r#"{"pools":[]}"#] {
        assert_eq!(
            bridge.request(client, availability, request).await.status(),
            StatusCode::FORBIDDEN
        );
    }
    let submission = r#"{"store_id":"1","invoice_id":"100","invoice_number":"100","order_id":"O1","lines":[{"line_id":"A","pool":"POOL","quantity":1}]}"#;
    let submit = bridge
        .request(bridge.client, "/api/digital-keys/invoices", submission)
        .await;
    let submitted = collect("submit invoice", StatusCode::OK, submit, 1024)
        .await
        .unwrap();
    let receipt = submitted.check().json_at::<Uuid>("/id").unwrap();
    let replay = bridge
        .request(bridge.client, "/api/digital-keys/invoices", submission)
        .await;
    let replay = collect("replay invoice", StatusCode::OK, replay, 1024)
        .await
        .unwrap();
    assert_eq!(replay.check().json_at::<Uuid>("/id").unwrap(), receipt);
    let receipt = receipt.to_string();
    let lookup = "/api/digital-keys/invoices/lookup";
    let external_id = r#"{"invoice_id":"100"}"#;
    let resolved = bridge.request(bridge.client, lookup, external_id).await;
    assert_eq!(resolved.status(), StatusCode::OK);
    let resolved: serde_json::Value = json_response("digital keys response", resolved, 1024).await;
    assert_eq!(resolved["id"], receipt);
    assert_eq!(resolved["issued"], false);
    assert_eq!(
        bridge
            .request(bridge.other_client, lookup, external_id)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    let path = format!("/api/digital-keys/invoices/{receipt}/delivery");
    let isolated = TestBridge {
        app: bridge.app.clone(),
        tenant: other_tenant,
        client: bridge.client,
        other_client: bridge.other_client,
    };
    for (target, body) in [(lookup, external_id), (path.as_str(), "{}")] {
        let denied = isolated.request(bridge.client, target, body).await;
        let denied = collect(
            "cross-tenant invoice access",
            StatusCode::NOT_FOUND,
            denied,
            1024,
        )
        .await
        .unwrap();
        denied.check().json::<rustok_web::ErrorBody>().unwrap();
        denied.check().json_missing("/id").unwrap();
        denied.check().json_missing("/product_key").unwrap();
    }
    let wrong = bridge.request(bridge.other_client, &path, "{}").await;
    assert_eq!(wrong.status(), StatusCode::NOT_FOUND);
    let owner = bridge.request(bridge.client, &path, "{}").await;
    let delivered = collect("invoice delivery", StatusCode::OK, owner, 1024)
        .await
        .unwrap();
    delivered.header(header::CACHE_CONTROL, "no-store").unwrap();
    let key = delivered
        .check()
        .json_at::<String>("/0/product_key")
        .unwrap();
    assert!(key == "DEMO-KEY-001", "unexpected fixture delivery key");
    assert_eq!(
        delivered
            .check()
            .json::<Vec<serde_json::Value>>()
            .unwrap()
            .len(),
        1
    );
    let resolved = bridge.request(bridge.client, lookup, external_id).await;
    assert_eq!(resolved.status(), StatusCode::OK);
    let resolved: serde_json::Value = json_response("digital keys response", resolved, 1024).await;
    assert_eq!(resolved["issued"], true);
    let ack_path = format!("/api/digital-keys/invoices/{receipt}/delivered");
    for (store, pool) in [("1", "EMPTY"), ("2", "POOL")] {
        let revoked = TestBridge {
            app: router(HttpState {
                vault: vault.clone(),
                policy: Some(SharedModuleEffectivePolicyReader(Arc::new(ActivePolicy))),
                stores: Arc::new(BTreeMap::from([(
                    client,
                    StoreBinding {
                        store_id: store.into(),
                        pools: BTreeSet::from([pool.into()]),
                        sales_channel: None,
                        issue_on_delivery: true,
                    },
                )])),
                accounting: None,
            }),
            ..bridge
        };
        assert_eq!(
            revoked.request(client, &ack_path, "{}").await.status(),
            StatusCode::NOT_FOUND
        );
    }
    let replay = bridge.request(client, &path, "{}").await;
    let replay = collect("replay delivery", StatusCode::OK, replay, 1024)
        .await
        .unwrap();
    replay.header(header::CACHE_CONTROL, "no-store").unwrap();
    assert!(
        replay.check().json_at::<String>("/0/product_key").unwrap() == key,
        "delivery replay changed the key"
    );
    assert_eq!(
        replay
            .check()
            .json::<Vec<serde_json::Value>>()
            .unwrap()
            .len(),
        1
    );
    let acknowledged = bridge.request(bridge.client, &ack_path, "{}").await;
    let acknowledged = collect("acknowledge delivery", StatusCode::OK, acknowledged, 1024)
        .await
        .unwrap();
    assert_eq!(
        acknowledged.check().json_at::<String>("/id").unwrap(),
        receipt
    );
    assert_eq!(
        bridge.request(bridge.client, &path, "{}").await.status(),
        StatusCode::CONFLICT
    );
    let response = bridge.request(client, availability, "{}").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value = json_response("digital keys response", response, 1024).await;
    assert_eq!(body, serde_json::json!({"POOL": 0, "EMPTY": 0}));

    let report = "/api/digital-keys/pool-report";
    for (app, request, empty_pool, expected_received, expected_sold) in [
        (client, "{}", "EMPTY", 1, 1),
        (other_client, "{}", "OTHER", 1, 0),
        (client, r#"{"until_ms":0}"#, "EMPTY", 0, 0),
    ] {
        let response = bridge.request(app, report, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = json_response("digital keys response", response, 4096).await;
        let rows = body.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.as_object().unwrap().len() == 5));
        assert!(rows.iter().any(|row| row["pool"] == empty_pool));
        let pool = rows.iter().find(|row| row["pool"] == "POOL").unwrap();
        assert_eq!(pool["received"], expected_received);
        assert_eq!(pool["sold"], expected_sold);
        assert_eq!(pool["available"], 0);
        assert_eq!(pool["updated_at_ms"].is_null(), expected_received == 0);
    }
    assert_eq!(
        bridge.request(Uuid::new_v4(), report, "{}").await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        bridge
            .request(client, report, r#"{"from_ms":1,"until_ms":1}"#)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        bridge
            .request(client, report, r#"{"pools":["OTHER"]}"#)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
}

mod matrix;
