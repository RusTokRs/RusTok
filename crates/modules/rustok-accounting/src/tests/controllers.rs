use std::sync::Arc;

use axum::{body::Body, http::Request};
use rustok_api::{
    context::{
        AuthContextExtension, AuthPrincipalContextExtension, AuthPrincipalKind,
        TenantContextExtension,
    },
    module_policy::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
        ModuleEffectivePolicyReaderError, ModuleEffectivePolicyView,
    },
};
use rustok_core::MigrationSource;
use sea_orm::{ConnectionTrait, Database, Statement};
use sea_orm_migration::SchemaManager;
use tower::ServiceExt;

use super::*;

struct Enabled(bool);

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for Enabled {
    async fn resolve(
        &self,
        _: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        Ok(ModuleEffectivePolicyView {
            policy_revision: "test".into(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "accounting".into(),
                enabled: self.0,
                selection_source: rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                policy_revision: "test".into(),
                denial_reasons: vec![],
            }],
        })
    }
}

fn account_request(
    tenant_id: Uuid,
    permission: Permission,
    principal: AuthPrincipalKind,
    idempotency_key: Option<&str>,
) -> Request<Body> {
    let mut request = Request::post("/api/accounting/accounts")
        .header(header::AUTHORIZATION, "Bearer test-direct-token")
        .header(header::CONTENT_TYPE, "application/json")
        .extension(TenantContextExtension(TenantContext {
            id: tenant_id,
            name: "Test Tenant".into(),
            slug: "test".into(),
            domain: None,
            settings: serde_json::Value::Null,
            default_locale: "en".into(),
            is_active: true,
        }))
        .extension(AuthContextExtension(AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: vec![permission],
            client_id: None,
            scopes: vec![],
            grant_type: "direct".into(),
        }))
        .extension(AuthPrincipalContextExtension(AuthPrincipalContext {
            kind: principal,
        }));
    if let Some(key) = idempotency_key {
        request = request.header("idempotency-key", key);
    }
    request
        .body(Body::from(
            r#"{"code":"bank","name":"Bank","account_type":"asset"}"#,
        ))
        .unwrap()
}

#[tokio::test]
async fn chart_creation_requires_operator_permission_enabled_module_and_replay_key() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY)")
        .await
        .unwrap();
    let manager = SchemaManager::new(&db);
    for migration in crate::AccountingModule.migrations() {
        migration.up(&manager).await.unwrap();
    }
    let tenant = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenants (id) VALUES ($1)",
        [tenant.into()],
    ))
    .await
    .unwrap();

    let runtime = HostRuntimeContext::new(db);
    let enabled = axum_router(
        &runtime
            .clone()
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Enabled(true)))),
    )
    .unwrap();
    let disabled = axum_router(
        &runtime.with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Enabled(false)))),
    )
    .unwrap();

    for (app, permission, principal, key, expected) in [
        (
            enabled.clone(),
            Permission::ACCOUNTING_READ,
            AuthPrincipalKind::DirectUser,
            Some("create"),
            StatusCode::FORBIDDEN,
        ),
        (
            enabled.clone(),
            Permission::ACCOUNTING_MANAGE,
            AuthPrincipalKind::Service,
            Some("create"),
            StatusCode::FORBIDDEN,
        ),
        (
            disabled,
            Permission::ACCOUNTING_MANAGE,
            AuthPrincipalKind::DirectUser,
            Some("create"),
            StatusCode::FORBIDDEN,
        ),
        (
            enabled.clone(),
            Permission::ACCOUNTING_MANAGE,
            AuthPrincipalKind::DirectUser,
            None,
            StatusCode::BAD_REQUEST,
        ),
        (
            enabled.clone(),
            Permission::ACCOUNTING_MANAGE,
            AuthPrincipalKind::DirectUser,
            Some("create"),
            StatusCode::OK,
        ),
    ] {
        let response = app
            .oneshot(account_request(tenant, permission, principal, key))
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }

    for (permission, limit, expected) in [
        (Permission::FLEX_ENTRIES_READ, 1, StatusCode::FORBIDDEN),
        (Permission::ACCOUNTING_READ, 0, StatusCode::BAD_REQUEST),
        (Permission::ACCOUNTING_READ, 1, StatusCode::OK),
    ] {
        let mut request = account_request(tenant, permission, AuthPrincipalKind::DirectUser, None);
        *request.method_mut() = axum::http::Method::GET;
        *request.uri_mut() = format!("/api/accounting/journal?limit={limit}")
            .parse()
            .unwrap();
        let response = enabled.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), expected);
        if expected == StatusCode::OK {
            let bytes = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                json,
                serde_json::json!({"entries": [], "next_before_id": null})
            );
        }
    }
}
