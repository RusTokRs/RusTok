// Migration-backed authenticated transport fixture shared by owner API scenarios.
#[path = "policy.rs"]
mod policy;

use crate::support::apply_blog_schema;
use axum::{Extension, Router, body::Body, http::StatusCode};
use rustok_api::{AuthContext, RequestContext, TenantContext};
use rustok_core::UserRole;
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_test_utils::response::axum::{CollectedResponse, collect};
use sea_orm::DatabaseConnection;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

pub type Fixture = (
    DatabaseConnection,
    TransactionalEventBus,
    TenantContext,
    AuthContext,
);

pub async fn fixture() -> Fixture {
    fixture_on(rustok_test_utils::setup_test_db().await).await
}

pub async fn fixture_on(db: DatabaseConnection) -> Fixture {
    apply_blog_schema(&db).await.unwrap();
    rustok_test_host::apply_module_access_schema(&db)
        .await
        .unwrap();
    let (tenant, auth) = seed_transport_actor(&db).await;
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    (db, bus, tenant, auth)
}

pub async fn seed_transport_actor(db: &DatabaseConnection) -> (TenantContext, AuthContext) {
    let tenant_id = Uuid::new_v4();
    let tenant = TenantContext {
        id: tenant_id,
        name: "Transport fixture".into(),
        slug: format!("transport-fixture-{tenant_id}"),
        domain: None,
        settings: json!({}),
        default_locale: "en".into(),
        is_active: true,
    };
    rustok_test_host::insert_project(
        db,
        tenant.id,
        &tenant.name,
        &tenant.slug,
        &tenant.default_locale,
        None,
    )
    .await
    .unwrap();
    rustok_test_host::enable_module(db, tenant.id, "blog", serde_json::json!({}))
        .await
        .unwrap();
    let auth = AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id: tenant.id,
        permissions: rustok_core::Rbac::permissions_for_role(&UserRole::Admin)
            .iter()
            .copied()
            .collect(),
        client_id: None,
        scopes: vec![],
        grant_type: "direct".into(),
    };
    (tenant, auth)
}

pub fn request_context(tenant: &TenantContext, auth: &AuthContext) -> RequestContext {
    RequestContext {
        tenant_id: tenant.id,
        user_id: Some(auth.user_id),
        channel_id: None,
        channel_slug: None,
        channel_resolution_source: None,
        locale: "fr".into(),
        correlation_id: Uuid::new_v4().to_string(),
    }
}

struct UnusedCategoryCleanup;

#[async_trait::async_trait]
impl rustok_blog::BlogCategoryDeleteCleanupPort for UnusedCategoryCleanup {
    async fn cleanup_in_tx(
        &self,
        _txn: &sea_orm::DatabaseTransaction,
        _tenant: rustok_api::StorageScope,
        _category: Uuid,
    ) -> Result<(), rustok_blog::BlogError> {
        Err(rustok_blog::BlogError::Validation(
            "This read/create transport fixture must never delete a category".to_string(),
        ))
    }
}

pub fn router(
    db: DatabaseConnection,
    bus: TransactionalEventBus,
    tenant: TenantContext,
    auth: Option<AuthContext>,
) -> Router {
    router_with_channel(db, bus, tenant, auth, false)
}

#[allow(dead_code)]
pub fn router_with_channel(
    db: DatabaseConnection,
    bus: TransactionalEventBus,
    tenant: TenantContext,
    auth: Option<AuthContext>,
    selected: bool,
) -> Router {
    let cleanup: Arc<dyn rustok_blog::BlogCategoryDeleteCleanupPort> =
        Arc::new(UnusedCategoryCleanup);
    let taxonomy_port = rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone());
    let mut host = rustok_api::HostRuntimeContext::new(db.clone())
        .with_shared_value(policy::reader(&db))
        .with_shared_value(bus)
        .with_shared_value(cleanup)
        .with_shared_value(taxonomy_port);
    if selected {
        host = host
            .with_shared_value(rustok_channel::ports::in_process_active_selection_port(db))
            .with_shared_value(rustok_channel::ports::in_process_channel_write_reference_port());
    }
    let router = rustok_blog::controllers::axum_router(&host)
        .unwrap()
        .layer(Extension(rustok_api::context::TenantContextExtension(
            tenant,
        )))
        .layer(Extension(rustok_api::ResolvedRequestLocale {
            requested_locale: Some("fr".into()),
            effective_locale: "fr".into(),
        }));
    match auth {
        Some(auth) => router.layer(Extension(rustok_api::context::AuthContextExtension(auth))),
        None => router,
    }
}

pub async fn http(
    router: Router,
    method: &'static str,
    path: &str,
    body: Value,
    expected: StatusCode,
) -> CollectedResponse {
    let response = send(router, method, path, body).await;
    collect(method, expected, response, 1024 * 1024)
        .await
        .unwrap()
}

pub async fn send(
    router: Router,
    method: &'static str,
    path: &str,
    body: Value,
) -> axum::response::Response {
    router
        .oneshot(
            axum::http::Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(if method == "GET" {
                    Body::empty()
                } else {
                    Body::from(body.to_string())
                })
                .unwrap(),
        )
        .await
        .unwrap()
}
