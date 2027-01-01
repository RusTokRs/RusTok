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
        assert_eq!(context.correlation_id, EXTERNAL_BUYER_TRACE);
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
const EXTERNAL_BUYER_TRACE: &str = "external-customer";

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
        Router,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use serde_json::Value;
    use tower::ServiceExt;
    use uuid::Uuid;

    async fn read(app: Router, path: &str) -> (StatusCode, Value) {
        let response = app
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("X-Correlation-ID", EXTERNAL_BUYER_TRACE)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    let fixture = ExternalBuyerFixture::new().await;
    let app = |buyer| fixture.rest(buyer);
    let buyer = fixture.buyer();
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
        assert_eq!(result["code"], "commerce_store_customer_unavailable");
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

#[cfg(not(feature = "mod-customer"))]
struct ExternalBuyerFixture {
    db: DatabaseConnection,
    tenant: rustok_api::TenantContext,
    auth: rustok_api::AuthContext,
}

#[cfg(not(feature = "mod-customer"))]
impl ExternalBuyerFixture {
    async fn new() -> Self {
        let tenant_id = uuid::Uuid::new_v4();
        Self {
            db: Database::connect("sqlite::memory:").await.unwrap(),
            tenant: rustok_api::TenantContext {
                id: tenant_id,
                name: "Test storefront".into(),
                slug: "test-storefront".into(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: "en".into(),
                is_active: true,
            },
            auth: rustok_api::AuthContext {
                user_id: uuid::Uuid::new_v4(),
                session_id: uuid::Uuid::new_v4(),
                tenant_id,
                permissions: vec![],
                client_id: None,
                scopes: vec![],
                grant_type: "direct".into(),
            },
        }
    }

    fn buyer(&self) -> CustomerResponse {
        let now = chrono::Utc::now();
        CustomerResponse {
            id: uuid::Uuid::new_v4(),
            tenant_id: self.tenant.id,
            user_id: Some(self.auth.user_id),
            email: "buyer@external.example".into(),
            first_name: None,
            last_name: None,
            phone: None,
            locale: None,
            metadata: serde_json::json!({}),
            created_at: now,
            updated_at: now,
        }
    }

    fn compose(&self, buyer: Option<CustomerResponse>) -> HostRuntimeContext {
        let server = ServerRuntimeContext::new(self.db.clone(), RustokSettings::default());
        let initial_host =
            host(&self.db).with_shared_value(rustok_cart::in_process_cart_storefront_port(
                self.db.clone(),
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            ));
        server.shared_insert(initial_host.shared_get::<TransactionalEventBus>().unwrap());

        let mut extensions = rustok_core::ModuleRuntimeExtensions::default();
        if let Some(buyer) = buyer {
            let provider: CustomerBinding = Arc::new(CustomerProvider(Some(buyer)));
            extensions.insert(provider);
        }
        attach_commerce_provider_registries(extensions.apply_to_host_runtime(initial_host), &server)
            .unwrap()
    }

    fn rest(&self, buyer: Option<CustomerResponse>) -> axum::Router {
        use axum::Extension;
        use rustok_api::{AuthContextExtension, ResolvedRequestLocale, TenantContextExtension};
        rustok_commerce::controllers::axum_router(&self.compose(buyer))
            .unwrap()
            .layer(Extension(AuthContextExtension(self.auth.clone())))
            .layer(Extension(TenantContextExtension(self.tenant.clone())))
            .layer(Extension(ResolvedRequestLocale {
                requested_locale: Some("en".into()),
                effective_locale: "en".into(),
            }))
    }

    fn graphql(
        &self,
        buyer: Option<CustomerResponse>,
    ) -> async_graphql::Schema<
        rustok_commerce::graphql::CommerceQuery,
        rustok_commerce::graphql::CommerceMutation,
        async_graphql::EmptySubscription,
    > {
        use async_graphql::{EmptySubscription, Schema};
        use rustok_api::{
            RequestContext, graphql::GraphqlRuntimeInputs,
            module_policy::SharedModuleEffectivePolicyReader,
        };
        use rustok_commerce::{
            graphql::{CommerceMutation, CommerceQuery},
            graphql_runtime::attach_schema_data,
        };
        let host = self
            .compose(buyer)
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(CommercePolicy(
                self.tenant.id,
            ))));
        let events = host.shared_get::<TransactionalEventBus>().unwrap();
        let inputs = GraphqlRuntimeInputs::new(host);
        let mounted = attach_schema_data(&inputs).unwrap();
        Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(inputs)
        .data(mounted)
        .data(self.db.clone())
        .data(events)
        .data(self.tenant.clone())
        .data(self.auth.clone())
        .data(RequestContext {
            tenant_id: self.tenant.id,
            user_id: Some(self.auth.user_id),
            channel_id: None,
            channel_slug: None,
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: EXTERNAL_BUYER_TRACE.into(),
        })
        .finish()
    }
}

#[cfg(not(feature = "mod-customer"))]
struct CommercePolicy(uuid::Uuid);

#[cfg(not(feature = "mod-customer"))]
#[async_trait]
impl rustok_api::module_policy::ModuleEffectivePolicyReader for CommercePolicy {
    async fn resolve(
        &self,
        tenant_id: uuid::Uuid,
    ) -> Result<
        rustok_api::ModuleEffectivePolicyView,
        rustok_api::module_policy::ModuleEffectivePolicyReaderError,
    > {
        use rustok_api::{
            ModuleEffectivePolicyDecisionView, ModuleEffectivePolicySelectionSource,
            ModuleEffectivePolicyView,
        };
        assert_eq!(tenant_id, self.0);
        let revision = "external-customer-fixture".to_owned();
        Ok(ModuleEffectivePolicyView {
            policy_revision: revision.clone(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "commerce".into(),
                enabled: true,
                selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                denial_reasons: vec![],
                policy_revision: revision,
            }],
        })
    }
}

#[cfg(not(feature = "mod-customer"))]
#[tokio::test]
async fn graphql_storefront_reads_external_buyer_and_keeps_private_reads_closed() {
    use uuid::Uuid;

    // No Customer or Order tables: private reads must refuse an unverified
    // identity before trying to access Order storage.
    let fixture = ExternalBuyerFixture::new().await;
    let schema = |buyer| fixture.graphql(buyer);
    let me = "{ storefrontMe { id email } }";
    let order = format!(
        r#"{{ storefrontOrder(id: "{}") {{ id }} }}"#,
        Uuid::new_v4()
    );
    let buyer = fixture.buyer();
    let response = schema(Some(buyer.clone())).execute(me).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let data = response.data.into_json().unwrap();
    assert_eq!(data["storefrontMe"]["id"], buyer.id.to_string());
    assert_eq!(data["storefrontMe"]["email"], buyer.email);

    for (selection, code) in [
        (None, "CUSTOMER_TEMPORARILY_UNAVAILABLE"),
        (
            Some(CustomerResponse {
                tenant_id: Uuid::new_v4(),
                ..buyer.clone()
            }),
            "CUSTOMER_OPERATION_FAILED",
        ),
        (
            Some(CustomerResponse {
                user_id: Some(Uuid::new_v4()),
                ..buyer.clone()
            }),
            "CUSTOMER_OPERATION_FAILED",
        ),
    ] {
        let mounted = schema(selection);
        for query in [me, order.as_str()] {
            let response = serde_json::to_value(mounted.execute(query).await).unwrap();
            assert_eq!(
                response["errors"][0]["extensions"]["code"], code,
                "{response}"
            );
            assert!(!response.to_string().contains(&buyer.email));
            assert!(!response.to_string().contains(&buyer.id.to_string()));
        }
    }
}

#[cfg(not(feature = "mod-customer"))]
#[tokio::test]
async fn storefront_cart_writes_keep_external_buyer_identity_without_customer_storage() {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use rustok_cart::entities::cart;
    use rustok_tenant::entities::{tenant, tenant_locale, tenant_module};
    use sea_orm::{ActiveModelTrait, EntityTrait, Schema, Set};
    use sea_orm_migration::SchemaManager;
    use serde_json::{Value, json};
    use tower::ServiceExt;
    use uuid::Uuid;

    async fn post_cart(app: axum::Router) -> (StatusCode, Value) {
        let response = app
            .oneshot(
                Request::post("/store/carts")
                    .header("X-Correlation-ID", EXTERNAL_BUYER_TRACE)
                    .header("Content-Type", "application/json")
                    .body(Body::from(r#"{"currency_code":"USD"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    let fixture = ExternalBuyerFixture::new().await;
    let manager = SchemaManager::new(&fixture.db);
    let sqlite = Schema::new(sea_orm::DbBackend::Sqlite);
    // Only the participating owner schema is needed for this scenario. There is
    // no local Customer table or Customer engine.
    for table in [
        sqlite.create_table_from_entity(tenant::Entity),
        sqlite.create_table_from_entity(tenant_module::Entity),
        sqlite.create_table_from_entity(tenant_locale::Entity),
    ] {
        manager.create_table(table).await.unwrap();
    }
    for migration in rustok_cart::migrations::migrations() {
        migration.up(&manager).await.unwrap();
    }
    let tenant_id = fixture.tenant.id;
    let mut tenant_row = tenant::ActiveModel::new(&fixture.tenant.name, &fixture.tenant.slug);
    tenant_row.id = Set(tenant_id);
    tenant_row.insert(&fixture.db).await.unwrap();
    let now = chrono::Utc::now().fixed_offset();
    tenant_locale::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        locale: Set("en".into()),
        name: Set("English".into()),
        native_name: Set("English".into()),
        is_default: Set(true),
        is_enabled: Set(true),
        fallback_locale: Set(None),
        policy_revision: Set(0),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&fixture.db)
    .await
    .unwrap();
    for slug in ["cart", "commerce"] {
        tenant_module::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            module_slug: Set(slug.into()),
            allowed: sea_orm::NotSet,
            enabled: Set(Some(true)),
            settings: Set(json!({})),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&fixture.db)
        .await
        .unwrap();
    }

    let mutation = r#"mutation { createStorefrontCart(input: { currencyCode: "USD" }) { cart { id customerId } } }"#;
    let buyer = fixture.buyer();
    let (status, rest) = post_cart(fixture.rest(Some(buyer.clone()))).await;
    assert_eq!(status, StatusCode::CREATED, "{rest}");
    assert_eq!(rest["cart"]["customer_id"], buyer.id.to_string());
    let response = fixture.graphql(Some(buyer.clone())).execute(mutation).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let graphql = response.data.into_json().unwrap();
    assert_eq!(
        graphql["createStorefrontCart"]["cart"]["customerId"],
        buyer.id.to_string()
    );

    for (owner, status, code) in [
        (
            None,
            StatusCode::SERVICE_UNAVAILABLE,
            "CUSTOMER_TEMPORARILY_UNAVAILABLE",
        ),
        (
            Some(CustomerResponse {
                user_id: Some(Uuid::new_v4()),
                ..buyer.clone()
            }),
            StatusCode::INTERNAL_SERVER_ERROR,
            "CUSTOMER_OPERATION_FAILED",
        ),
    ] {
        let (actual_status, body) = post_cart(fixture.rest(owner.clone())).await;
        assert_eq!(actual_status, status, "{body}");
        let gql = serde_json::to_value(fixture.graphql(owner).execute(mutation).await).unwrap();
        assert_eq!(gql["errors"][0]["extensions"]["code"], code, "{gql}");
    }

    let stored = cart::Entity::find().all(&fixture.db).await.unwrap();
    assert_eq!(
        stored.len(),
        2,
        "refused requests must not write or fall back to guest"
    );
    for row in stored {
        assert_eq!(row.tenant_id, tenant_id);
        assert_eq!(row.customer_id, Some(buyer.id));
    }
}
