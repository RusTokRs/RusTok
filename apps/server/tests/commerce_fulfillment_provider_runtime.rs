#![cfg(all(feature = "mod-commerce", feature = "mod-fulfillment"))]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use rustok_api::HostRuntimeContext;
use rustok_commerce::graphql_runtime::{
    CommerceFulfillmentLifecycleReadRuntime, CommerceShippingOptionReadRuntime,
};
use rustok_core::ModuleRuntimeExtensions;
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_server::{
    common::settings::RustokSettings,
    services::{
        commerce_provider_runtime::attach_commerce_provider_registries,
        server_runtime_context::ServerRuntimeContext,
    },
};
use sea_orm::Database;

#[tokio::test]
async fn commerce_prefers_registered_fulfillment_readers_to_the_builtin_readers() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let host = || HostRuntimeContext::new(db.clone()).with_shared_value(events.clone());

    // Distinct bindings let us identify the selected objects without calling
    // a carrier or even creating Fulfillment tables.
    let builtin = attach_commerce_provider_registries(host(), &server).unwrap();
    let builtin_shipping = builtin
        .shared_get::<CommerceShippingOptionReadRuntime>()
        .unwrap();
    let builtin_lifecycle = builtin
        .shared_get::<CommerceFulfillmentLifecycleReadRuntime>()
        .unwrap();

    let selected_shipping = CommerceShippingOptionReadRuntime::in_process(db.clone());
    let selected_lifecycle = CommerceFulfillmentLifecycleReadRuntime::in_process(db.clone());
    assert!(!Arc::ptr_eq(
        &builtin_shipping.shipping_option_read_port(),
        &selected_shipping.shipping_option_read_port(),
    ));
    assert!(!Arc::ptr_eq(
        &builtin_lifecycle.fulfillment_read_port(),
        &selected_lifecycle.fulfillment_read_port(),
    ));

    let mut extensions = ModuleRuntimeExtensions::default();
    extensions.insert(selected_shipping.clone());
    extensions.insert(selected_lifecycle.clone());

    let attached =
        attach_commerce_provider_registries(extensions.apply_to_host_runtime(host()), &server)
            .unwrap();
    let inherited = attach_commerce_provider_registries(host(), &server).unwrap();
    for runtime in [&attached, &inherited] {
        let shipping = runtime
            .shared_get::<CommerceShippingOptionReadRuntime>()
            .unwrap();
        let lifecycle = runtime
            .shared_get::<CommerceFulfillmentLifecycleReadRuntime>()
            .unwrap();
        assert!(Arc::ptr_eq(
            &shipping.shipping_option_read_port(),
            &selected_shipping.shipping_option_read_port(),
        ));
        assert!(Arc::ptr_eq(
            &shipping.shipping_option_admin_read_port(),
            &selected_shipping.shipping_option_admin_read_port(),
        ));
        assert!(Arc::ptr_eq(
            &lifecycle.fulfillment_read_port(),
            &selected_lifecycle.fulfillment_read_port(),
        ));
    }
}

struct ExternalShippingOptions {
    tenant_id: uuid::Uuid,
    rows: Option<Vec<rustok_fulfillment_ports::ShippingOptionResponse>>,
    list_calls: AtomicUsize,
}

#[async_trait::async_trait]
impl rustok_fulfillment_ports::ShippingOptionReadPort for ExternalShippingOptions {
    async fn list_shipping_option_projections(
        &self,
        context: rustok_api::PortContext,
        request: rustok_fulfillment_ports::ListShippingOptionProjectionsRequest,
    ) -> Result<Vec<rustok_fulfillment_ports::ShippingOptionResponse>, rustok_api::PortError> {
        self.list_calls.fetch_add(1, Ordering::Relaxed);
        assert_eq!(context.tenant_id, self.tenant_id.to_string());
        assert!(context.channel.is_none());
        assert_eq!(request.requested_locale.as_deref(), Some("en"));
        assert_eq!(request.tenant_default_locale.as_deref(), Some("en"));
        self.rows.clone().ok_or_else(|| {
            rustok_api::PortError::unavailable("test.provider_offline", "private provider detail")
        })
    }

    async fn read_shipping_option_projection(
        &self,
        _: rustok_api::PortContext,
        _: rustok_fulfillment_ports::ReadShippingOptionProjectionRequest,
    ) -> Result<rustok_fulfillment_ports::ShippingOptionResponse, rustok_api::PortError> {
        panic!("storefront shipping discovery must use the list contract")
    }
}

#[async_trait::async_trait]
impl rustok_fulfillment_ports::ShippingOptionAdminReadPort for ExternalShippingOptions {
    async fn list_all_shipping_option_projections(
        &self,
        context: rustok_api::PortContext,
        _: rustok_fulfillment_ports::ListAllShippingOptionProjectionsRequest,
    ) -> Result<Vec<rustok_fulfillment_ports::ShippingOptionResponse>, rustok_api::PortError> {
        assert_eq!(context.tenant_id, self.tenant_id.to_string());
        self.rows.clone().ok_or_else(|| {
            rustok_api::PortError::unavailable("test.provider_offline", "private provider detail")
        })
    }
}

#[tokio::test]
async fn storefront_lists_external_shipping_options_without_local_shipping_storage() {
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use rustok_api::{ResolvedRequestLocale, TenantContext, TenantContextExtension};
    use rustok_fulfillment_ports::{ShippingOptionReadBinding, ShippingOptionResponse};
    use rustok_tenant::entities::{tenant, tenant_locale};
    use sea_orm::{ActiveModelTrait, Schema};
    use sea_orm_migration::SchemaManager;
    use serde_json::{Value, json};
    use tower::ServiceExt;
    use uuid::Uuid;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    let manager = SchemaManager::new(&db);
    let schema = Schema::new(sea_orm::DbBackend::Sqlite);
    manager
        .create_table(schema.create_table_from_entity(tenant::Entity))
        .await
        .unwrap();
    manager
        .create_table(schema.create_table_from_entity(tenant_locale::Entity))
        .await
        .unwrap();
    let tenant_row = tenant::ActiveModel::new("External shipping", "external-shipping")
        .insert(&db)
        .await
        .unwrap();
    assert!(!manager.has_table("shipping_options").await.unwrap());

    let tenant = TenantContext {
        id: tenant_row.id,
        name: tenant_row.name,
        slug: tenant_row.slug,
        domain: None,
        settings: json!({}),
        default_locale: "en".into(),
        is_active: true,
    };
    let valid = ShippingOptionResponse {
        id: Uuid::new_v4(),
        tenant_id: tenant.id,
        name: "External delivery".into(),
        currency_code: "EUR".into(),
        amount: "7.50".parse().unwrap(),
        provider_id: "external".into(),
        active: true,
        allowed_shipping_profile_slugs: None,
        metadata: json!({}),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        requested_locale: Some("en".into()),
        effective_locale: Some("en".into()),
        available_locales: vec!["en".into()],
        translation_revision: "external".into(),
        translations: vec![],
    };
    let usd = ShippingOptionResponse {
        id: Uuid::new_v4(),
        currency_code: "USD".into(),
        ..valid.clone()
    };
    let foreign = ShippingOptionResponse {
        tenant_id: Uuid::new_v4(),
        name: "Foreign delivery".into(),
        ..usd.clone()
    };

    for (rows, expected_status, code) in [
        (Some(vec![valid.clone(), usd]), StatusCode::OK, None),
        (
            Some(vec![valid.clone(), foreign]),
            StatusCode::INTERNAL_SERVER_ERROR,
            Some("commerce_store_shipping_failed"),
        ),
        (
            None,
            StatusCode::SERVICE_UNAVAILABLE,
            Some("commerce_store_shipping_unavailable"),
        ),
    ] {
        let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        server.shared_insert(events.clone());
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(events)
            .with_shared_value(rustok_cart::in_process_cart_storefront_port(db.clone()));
        let mut extensions = ModuleRuntimeExtensions::default();
        let provider = Arc::new(ExternalShippingOptions {
            tenant_id: tenant.id,
            rows,
            list_calls: AtomicUsize::new(0),
        });
        // The module has only the owner contract; the server builds Commerce's wrapper.
        extensions.insert(ShippingOptionReadBinding {
            storefront: provider.clone(),
            admin: provider.clone(),
        });
        // Confirm the public binding wins over precomposed server and host readers.
        let cached = attach_commerce_provider_registries(host, &server).unwrap();
        let attached =
            attach_commerce_provider_registries(extensions.apply_to_host_runtime(cached), &server)
                .unwrap();
        if expected_status == StatusCode::OK {
            let selected = attached
                .shared_get::<CommerceShippingOptionReadRuntime>()
                .unwrap();
            let admin_rows = selected
                .shipping_option_admin_read_port()
                .list_all_shipping_option_projections(
                    rustok_api::PortContext::new(
                        tenant.id.to_string(),
                        rustok_api::PortActor::service("shipping-read-test"),
                        "en",
                        "shipping-read-test",
                    )
                    .with_deadline(std::time::Duration::from_secs(2)),
                    Default::default(),
                )
                .await
                .unwrap();
            assert_eq!(admin_rows.len(), 2);
            assert_eq!(admin_rows[0].id, valid.id);
        }
        let app = rustok_commerce::controllers::axum_router(&attached)
            .unwrap()
            .layer(Extension(TenantContextExtension(tenant.clone())))
            .layer(Extension(ResolvedRequestLocale {
                requested_locale: Some("en".into()),
                effective_locale: "en".into(),
            }));
        let response = app
            .oneshot(
                Request::get("/store/shipping-options?currency_code=EUR")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(status, expected_status, "{body}");
        assert_eq!(provider.list_calls.load(Ordering::Relaxed), 1);
        if let Some(code) = code {
            assert_eq!(body["code"], code, "{body}");
            assert!(!body.to_string().contains("private provider detail"));
            assert!(!body.to_string().contains("Foreign delivery"));
            assert!(!body.to_string().contains("External delivery"));
        } else {
            let options = body.as_array().unwrap();
            assert_eq!(options.len(), 1);
            assert_eq!(options[0]["id"], json!(valid.id));
            assert_eq!(options[0]["name"], valid.name);
        }
    }
}
