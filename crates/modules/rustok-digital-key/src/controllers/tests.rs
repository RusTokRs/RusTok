use axum::{
    body::{Body, to_bytes},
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
                permissions: vec![
                    Permission::DIGITAL_KEYS_CREATE,
                    Permission::DIGITAL_KEYS_RESOLVE,
                ],
                scopes: vec!["digital_keys:create".into(), "digital_keys:resolve".into()],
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
    let stores = [client, other_client]
        .into_iter()
        .map(|client| {
            (
                client,
                StoreBinding {
                    store_id: "1".into(),
                    pools: BTreeSet::from(["POOL".into()]),
                    issue_on_delivery: true,
                },
            )
        })
        .collect();
    let bridge = TestBridge {
        app: router(HttpState {
            vault,
            policy: Some(SharedModuleEffectivePolicyReader(Arc::new(ActivePolicy))),
            stores: Arc::new(stores),
            accounting: None,
        }),
        tenant,
        client,
        other_client,
    };
    let submit = bridge.request(bridge.client, "/api/digital-keys/invoices",
        r#"{"store_id":"1","invoice_id":"100","invoice_number":"100","order_id":"O1","lines":[{"line_id":"A","pool":"POOL","quantity":1}]}"#).await;
    assert_eq!(submit.status(), StatusCode::OK);
    let response: serde_json::Value =
        serde_json::from_slice(&to_bytes(submit.into_body(), 1024).await.unwrap()).unwrap();
    let receipt = response["id"].as_str().unwrap();
    let path = format!("/api/digital-keys/invoices/{receipt}/delivery");
    let wrong = bridge.request(bridge.other_client, &path, "{}").await;
    assert_eq!(wrong.status(), StatusCode::NOT_FOUND);
    let owner = bridge.request(bridge.client, &path, "{}").await;
    assert_eq!(owner.status(), StatusCode::OK);
    assert_eq!(owner.headers()[header::CACHE_CONTROL], "no-store");
    let payload: serde_json::Value =
        serde_json::from_slice(&to_bytes(owner.into_body(), 1024).await.unwrap()).unwrap();
    assert_eq!(payload[0]["product_key"], "DEMO-KEY-001");
    let ack_path = format!("/api/digital-keys/invoices/{receipt}/delivered");
    assert_eq!(
        bridge
            .request(bridge.client, &ack_path, "{}")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        bridge.request(bridge.client, &path, "{}").await.status(),
        StatusCode::CONFLICT
    );
}
