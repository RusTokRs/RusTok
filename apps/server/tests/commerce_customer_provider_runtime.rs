#![cfg(feature = "mod-commerce")]

use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{HostRuntimeContext, PortContext, PortError};
use rustok_customer_ports::{
    CustomerListProjectionRequest, CustomerListProjectionResponse, CustomerProfileEnrichment,
    CustomerProfileEnrichmentRequest, CustomerProjectionRequest, CustomerReadPort,
    CustomerResponse, CustomerUserProjectionRequest,
};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_server::{
    common::settings::RustokSettings,
    modules::{ManifestManager, ModulesManifest},
    services::{
        commerce_provider_runtime::attach_commerce_provider_registries,
        server_runtime_context::ServerRuntimeContext,
    },
};
use sea_orm::{Database, DatabaseConnection};

struct CustomerProvider(Option<CustomerResponse>);

#[async_trait]
impl CustomerReadPort for CustomerProvider {
    async fn read_customer_projection(
        &self,
        _: PortContext,
        _: CustomerProjectionRequest,
    ) -> Result<CustomerResponse, PortError> {
        unreachable!("composition must not call the provider")
    }

    async fn read_customer_projection_by_user(
        &self,
        context: PortContext,
        request: CustomerUserProjectionRequest,
    ) -> Result<CustomerResponse, PortError> {
        let buyer = self
            .0
            .as_ref()
            .expect("composition must not call the provider");
        assert_eq!(context.actor.id, request.user_id.to_string());
        assert_eq!(context.correlation_id, "external-customer-http");
        assert_eq!(context.locale, "en");
        Ok(buyer.clone())
    }

    async fn list_customer_projections(
        &self,
        _: PortContext,
        _: CustomerListProjectionRequest,
    ) -> Result<CustomerListProjectionResponse, PortError> {
        unreachable!("composition must not call the provider")
    }

    async fn list_profile_enrichment(
        &self,
        _: PortContext,
        _: CustomerProfileEnrichmentRequest,
    ) -> Result<Vec<CustomerProfileEnrichment>, PortError> {
        unreachable!("composition must not call the provider")
    }
}

type CustomerBinding = Arc<dyn CustomerReadPort>;

fn host(db: &DatabaseConnection) -> HostRuntimeContext {
    HostRuntimeContext::new(db.clone()).with_shared_value(TransactionalEventBus::new(Arc::new(
        OutboxTransport::new(db.clone()),
    )))
}

#[tokio::test]
async fn commerce_publishes_the_same_customer_binding_even_without_the_embedded_module() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let registry = rustok_distribution::build_registry();
    assert_eq!(
        registry.get("customer").is_some(),
        cfg!(feature = "mod-customer")
    );
    let commerce = registry.get("commerce").expect("Commerce is registered");
    assert!(!commerce.dependencies().contains(&"customer"));

    let mut manifest: ModulesManifest =
        toml::from_str(include_str!("../../../modules.toml")).unwrap();
    manifest
        .modules
        .retain(|slug, _| registry.get(slug).is_some());
    manifest
        .settings
        .default_enabled
        .retain(|slug| registry.get(slug).is_some());
    ManifestManager::validate_with_registry(&manifest, &registry).unwrap();

    let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
    let initial = attach_commerce_provider_registries(host(&db), &server).unwrap();
    assert_eq!(
        initial.shared_get::<CustomerBinding>().is_some(),
        cfg!(feature = "mod-customer")
    );

    let server_provider: CustomerBinding = Arc::new(CustomerProvider(None));
    server.shared_insert(server_provider.clone());
    let inherited = attach_commerce_provider_registries(host(&db), &server).unwrap();
    assert!(Arc::ptr_eq(
        &inherited.shared_get::<CustomerBinding>().unwrap(),
        &server_provider
    ));

    let host_provider: CustomerBinding = Arc::new(CustomerProvider(None));
    let attached = attach_commerce_provider_registries(
        host(&db).with_shared_value(host_provider.clone()),
        &server,
    )
    .unwrap();
    assert!(Arc::ptr_eq(
        &attached.shared_get::<CustomerBinding>().unwrap(),
        &host_provider
    ));
    assert!(Arc::ptr_eq(
        &server.shared_get::<CustomerBinding>().unwrap(),
        &host_provider
    ));
}

/// Composes the normal server owner bindings and invokes the mounted storefront
/// route. Authentication is injected as a verified request extension, and the
/// empty local database intentionally has no Customer tables.
#[cfg(not(feature = "mod-customer"))]
#[tokio::test]
async fn storefront_reads_the_external_buyer_without_the_embedded_customer() {
    use axum::{
        Extension, Router,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use rustok_api::{
        AuthContext, AuthContextExtension, ResolvedRequestLocale, TenantContext,
        TenantContextExtension,
    };
    use rustok_core::ModuleRuntimeExtensions;
    use serde_json::{Value, json};
    use tower::ServiceExt;
    use uuid::Uuid;

    async fn read(app: Router, path: &str) -> (StatusCode, Value) {
        let response = app
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("X-Correlation-ID", "external-customer-http")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let retailer = TenantContext {
        id: tenant_id,
        name: "Test storefront".into(),
        slug: "test-storefront".into(),
        domain: None,
        settings: json!({}),
        default_locale: "en".into(),
        is_active: true,
    };
    let auth = AuthContext {
        user_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".into(),
    };

    let app = |buyer: Option<CustomerResponse>| {
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let host =
            host(&db).with_shared_value(rustok_cart::in_process_cart_storefront_port(db.clone()));
        server.shared_insert(host.shared_get::<TransactionalEventBus>().unwrap());

        let mut extensions = ModuleRuntimeExtensions::default();
        if let Some(buyer) = buyer {
            let provider: CustomerBinding = Arc::new(CustomerProvider(Some(buyer)));
            extensions.insert(provider);
        }
        let composed =
            attach_commerce_provider_registries(extensions.apply_to_host_runtime(host), &server)
                .unwrap();
        rustok_commerce::controllers::axum_router(&composed)
            .unwrap()
            .layer(Extension(AuthContextExtension(auth.clone())))
            .layer(Extension(TenantContextExtension(retailer.clone())))
            .layer(Extension(ResolvedRequestLocale {
                requested_locale: Some("en".into()),
                effective_locale: "en".into(),
            }))
    };

    let now = chrono::Utc::now();
    let buyer = CustomerResponse {
        id: Uuid::new_v4(),
        tenant_id,
        user_id: Some(user_id),
        email: "buyer@external.example".into(),
        first_name: None,
        last_name: None,
        phone: None,
        locale: None,
        metadata: json!({}),
        created_at: now,
        updated_at: now,
    };
    let me = "/store/customers/me";
    let order = format!("/store/orders/{}", Uuid::new_v4());
    let (status, result) = read(app(Some(buyer.clone())), me).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["id"], buyer.id.to_string());
    assert_eq!(result["email"], buyer.email);

    let without_provider = app(None);
    for path in [me, order.as_str()] {
        let (status, result) = read(without_provider.clone(), path).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}: {result}");
        assert_eq!(
            result["code"],
            "commerce_store_customer_unavailable"
        );
    }

    let foreign = app(Some(CustomerResponse {
        tenant_id: Uuid::new_v4(),
        ..buyer
    }));
    for path in [me, order.as_str()] {
        let (status, result) = read(foreign.clone(), path).await;
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{path}: {result}"
        );
        assert_eq!(result["code"], "commerce_store_customer_failed");
        assert!(!result.to_string().contains("buyer@external.example"));
    }
}
