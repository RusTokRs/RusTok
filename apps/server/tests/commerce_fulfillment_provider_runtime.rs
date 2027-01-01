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

    let selected_shipping = CommerceShippingOptionReadRuntime::new(
        rustok_fulfillment::in_process_shipping_option_read_port(db.clone()),
        rustok_fulfillment::in_process_shipping_option_admin_read_port(db.clone()),
    );
    let selected_lifecycle = CommerceFulfillmentLifecycleReadRuntime::new(
        rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
    );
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

#[tokio::test]
async fn shipping_option_pair_and_writer_can_be_independently_withheld_at_real_host() {
    use rustok_fulfillment_ports::{
        ShippingOptionAdminCommandPort, ShippingOptionAdminCommandRuntime,
        ShippingOptionReadBinding,
    };
    type Write = Arc<dyn ShippingOptionAdminCommandPort>;
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let host = HostRuntimeContext::new(db.clone()).with_shared_value(events);
    let read = CommerceShippingOptionReadRuntime::new(
        rustok_fulfillment::in_process_shipping_option_read_port(db.clone()),
        rustok_fulfillment::in_process_shipping_option_admin_read_port(db.clone()),
    );
    let write = ShippingOptionAdminCommandRuntime::new(
        rustok_fulfillment::in_process_shipping_option_admin_command_port(db.clone()),
    );
    let selected = attach_commerce_provider_registries(
        host.clone()
            .with_shared_value(read.clone())
            .with_shared_value(write.clone()),
        &server,
    )
    .unwrap();
    assert!(
        selected
            .shared_get::<Option<ShippingOptionReadBinding>>()
            .flatten()
            .is_some()
    );
    assert!(selected.shared_get::<Option<Write>>().flatten().is_some());
    let no_read = attach_commerce_provider_registries(
        host.clone()
            .with_shared_value(read.clone())
            .with_shared_value(None::<ShippingOptionReadBinding>),
        &server,
    )
    .unwrap();
    assert!(
        no_read
            .shared_get::<Option<ShippingOptionReadBinding>>()
            .unwrap()
            .is_none()
    );
    assert!(no_read.shared_get::<Option<Write>>().flatten().is_some());
    let no_write = attach_commerce_provider_registries(
        host.clone()
            .with_shared_value(write.clone())
            .with_shared_value(None::<Write>),
        &server,
    )
    .unwrap();
    assert!(
        no_write
            .shared_get::<Option<ShippingOptionReadBinding>>()
            .flatten()
            .is_some()
    );
    assert!(no_write.shared_get::<Option<Write>>().unwrap().is_none());
    let disabled = attach_commerce_provider_registries(
        host.with_shared_value(rustok_core::ModuleRegistry::new()),
        &server,
    )
    .unwrap();
    assert!(
        disabled
            .shared_get::<Option<ShippingOptionReadBinding>>()
            .unwrap()
            .is_none()
    );
    assert!(disabled.shared_get::<Option<Write>>().unwrap().is_none());
}

#[tokio::test]
async fn checkout_execution_authority_is_selected_or_withheld_in_real_host() {
    use rustok_fulfillment_ports::{
        CheckoutFulfillmentExecutionBinding, CheckoutFulfillmentExecutionPort,
    };
    type Execution = Arc<dyn CheckoutFulfillmentExecutionPort>;
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let host = HostRuntimeContext::new(db.clone()).with_shared_value(events);
    let native = attach_commerce_provider_registries(host.clone(), &server).unwrap();
    assert!(native.shared_get::<Option<Execution>>().unwrap().is_some());
    let explicit = rustok_fulfillment::in_process_checkout_fulfillment_execution_port(db);
    let mut binding = CheckoutFulfillmentExecutionBinding::default();
    binding.register(explicit.clone()).unwrap();
    let selected = attach_commerce_provider_registries(
        host.clone().with_shared_value(binding.clone()),
        &server,
    )
    .unwrap();
    assert!(Arc::ptr_eq(
        &selected
            .shared_get::<Option<Execution>>()
            .flatten()
            .unwrap(),
        &explicit
    ));
    let withheld = attach_commerce_provider_registries(
        host.clone()
            .with_shared_value(binding.clone())
            .with_shared_value(explicit.clone())
            .with_shared_value(None::<Execution>),
        &server,
    )
    .unwrap();
    assert!(
        withheld
            .shared_get::<Option<Execution>>()
            .unwrap()
            .is_none()
    );
    let disabled = attach_commerce_provider_registries(
        host.with_shared_value(binding)
            .with_shared_value(Some(explicit))
            .with_shared_value(rustok_core::ModuleRegistry::new()),
        &server,
    )
    .unwrap();
    assert!(
        disabled
            .shared_get::<Option<Execution>>()
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn lifecycle_and_create_commands_are_independently_selected_in_real_host() {
    use rustok_fulfillment_ports::{
        FulfillmentAdminCommandPort, FulfillmentAdminCommandRuntime,
        FulfillmentAdminCreateCommandPort, FulfillmentAdminCreateCommandRuntime,
    };
    type Lifecycle = Arc<dyn FulfillmentAdminCommandPort>;
    type Create = Arc<dyn FulfillmentAdminCreateCommandPort>;
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let host = HostRuntimeContext::new(db.clone()).with_shared_value(events);
    let provider =
        rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider();
    let lifecycle =
        rustok_fulfillment::in_process_fulfillment_admin_command_port(db.clone(), provider.clone());
    let create = rustok_fulfillment::in_process_fulfillment_admin_create_command_port(db, provider);
    let selected = attach_commerce_provider_registries(
        host.clone()
            .with_shared_value(Some(lifecycle.clone()))
            .with_shared_value(Some(create.clone())),
        &server,
    )
    .unwrap();
    assert!(Arc::ptr_eq(
        &selected
            .shared_get::<Option<Lifecycle>>()
            .flatten()
            .unwrap(),
        &lifecycle
    ));
    assert!(Arc::ptr_eq(
        &selected.shared_get::<Option<Create>>().flatten().unwrap(),
        &create
    ));
    let stale = host
        .clone()
        .with_shared_value(FulfillmentAdminCommandRuntime::new(lifecycle.clone()))
        .with_shared_value(FulfillmentAdminCreateCommandRuntime::new(create.clone()));
    let no_lifecycle = attach_commerce_provider_registries(
        stale.clone().with_shared_value(None::<Lifecycle>),
        &server,
    )
    .unwrap();
    assert!(
        no_lifecycle
            .shared_get::<Option<Lifecycle>>()
            .unwrap()
            .is_none()
    );
    assert!(Arc::ptr_eq(
        &no_lifecycle
            .shared_get::<Option<Create>>()
            .flatten()
            .unwrap(),
        &create
    ));
    let no_create = attach_commerce_provider_registries(
        stale.clone().with_shared_value(None::<Create>),
        &server,
    )
    .unwrap();
    assert!(no_create.shared_get::<Option<Create>>().unwrap().is_none());
    assert!(Arc::ptr_eq(
        &no_create
            .shared_get::<Option<Lifecycle>>()
            .flatten()
            .unwrap(),
        &lifecycle
    ));
    let disabled = attach_commerce_provider_registries(
        stale.with_shared_value(rustok_core::ModuleRegistry::new()),
        &server,
    )
    .unwrap();
    assert!(
        disabled
            .shared_get::<Option<Lifecycle>>()
            .unwrap()
            .is_none()
    );
    assert!(disabled.shared_get::<Option<Create>>().unwrap().is_none());
}

#[tokio::test]
async fn lifecycle_reader_optional_withdrawal_is_authoritative_at_real_host_selection() {
    type Read = Arc<dyn rustok_fulfillment_ports::FulfillmentReadPort>;
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let host = HostRuntimeContext::new(db.clone()).with_shared_value(events);
    let owner = CommerceFulfillmentLifecycleReadRuntime::new(
        rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
    );
    let selected =
        attach_commerce_provider_registries(host.clone().with_shared_value(owner.clone()), &server)
            .unwrap();
    assert!(Arc::ptr_eq(
        &selected.shared_get::<Option<Read>>().flatten().unwrap(),
        &owner.fulfillment_read_port()
    ));
    let withheld = attach_commerce_provider_registries(
        host.clone()
            .with_shared_value(owner.clone())
            .with_shared_value(None::<Read>),
        &server,
    )
    .unwrap();
    assert!(withheld.shared_get::<Option<Read>>().unwrap().is_none());
    let disabled = attach_commerce_provider_registries(
        host.clone()
            .with_shared_value(owner.clone())
            .with_shared_value(rustok_core::ModuleRegistry::new()),
        &server,
    )
    .unwrap();
    assert!(disabled.shared_get::<Option<Read>>().unwrap().is_none());
    let inherited = attach_commerce_provider_registries(host, &server).unwrap();
    assert!(Arc::ptr_eq(
        &inherited.shared_get::<Option<Read>>().flatten().unwrap(),
        &owner.fulfillment_read_port()
    ));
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
            .with_shared_value(rustok_cart::in_process_cart_storefront_port(
                db.clone(),
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            ));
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

mod lifecycle_reads {
    use super::*;
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use rustok_api::{
        AuthContext, AuthContextExtension, Permission, PortActorKind, PortContext, PortError,
        ResolvedRequestLocale, TenantContext, TenantContextExtension,
    };
    use rustok_fulfillment_ports::{
        FindLatestFulfillmentByOrderProjectionRequest, FulfillmentLifecycleReadBinding,
        FulfillmentProjectionPage, FulfillmentReadPort, FulfillmentResponse,
        ListFulfillmentProjectionsRequest, ReadFulfillmentProjectionRequest,
    };
    use serde_json::{Value, json};
    use tower::ServiceExt;
    use uuid::Uuid;

    struct ExternalShipments {
        expected_tenant: Uuid,
        expected_user: Uuid,
        projection: Result<FulfillmentResponse, PortError>,
        detail_calls: AtomicUsize,
        list_calls: AtomicUsize,
    }

    impl ExternalShipments {
        fn assert_context(&self, context: PortContext) {
            assert_eq!(context.tenant_id, self.expected_tenant.to_string());
            assert_eq!(context.actor.kind, PortActorKind::User);
            assert_eq!(context.actor.id, self.expected_user.to_string());
            assert_eq!(context.deadline_ms, Some(2_000));
        }

        fn register(self: &Arc<Self>, extensions: &mut ModuleRuntimeExtensions) {
            let binding = extensions.get_or_insert_with(FulfillmentLifecycleReadBinding::default);
            binding.register(self.clone()).unwrap();
            let duplicate = binding.register(self.clone()).unwrap_err();
            assert_eq!(
                duplicate.code,
                "fulfillment.lifecycle_reader_already_registered"
            );
        }
    }

    #[async_trait::async_trait]
    impl FulfillmentReadPort for ExternalShipments {
        async fn read_fulfillment_projection(
            &self,
            context: PortContext,
            request: ReadFulfillmentProjectionRequest,
        ) -> Result<FulfillmentResponse, PortError> {
            self.detail_calls.fetch_add(1, Ordering::Relaxed);
            self.assert_context(context);
            let row = self.projection.clone()?;
            if request.fulfillment_id == row.id {
                Ok(row)
            } else {
                Err(PortError::not_found(
                    "fulfillment.not_found",
                    "shipment not found",
                ))
            }
        }

        async fn list_fulfillment_projections(
            &self,
            context: PortContext,
            request: ListFulfillmentProjectionsRequest,
        ) -> Result<FulfillmentProjectionPage, PortError> {
            self.list_calls.fetch_add(1, Ordering::Relaxed);
            self.assert_context(context);
            let row = self.projection.clone()?;
            assert_eq!(request.order_id, Some(row.order_id));
            Ok(FulfillmentProjectionPage {
                items: vec![row],
                total: 1,
            })
        }

        async fn find_latest_fulfillment_by_order_projection(
            &self,
            _: PortContext,
            _: FindLatestFulfillmentByOrderProjectionRequest,
        ) -> Result<Option<FulfillmentResponse>, PortError> {
            panic!("these routes only use shipment list and detail")
        }
    }

    #[tokio::test]
    async fn mounted_shipment_reads_use_the_module_binding_without_local_shipments() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        assert!(
            !sea_orm_migration::SchemaManager::new(&db)
                .has_table("fulfillments")
                .await
                .unwrap()
        );
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let tenant = TenantContext {
            id: tenant_id,
            name: "External shipments".into(),
            slug: "external-shipments".into(),
            domain: None,
            settings: json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        let auth = AuthContext {
            user_id,
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: vec![Permission::FULFILLMENTS_READ],
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".into(),
        };
        let row = FulfillmentResponse {
            id: Uuid::new_v4(),
            tenant_id,
            order_id: Uuid::new_v4(),
            shipping_option_id: None,
            customer_id: None,
            status: "shipped".into(),
            carrier: Some("external shipment".into()),
            tracking_number: None,
            delivered_note: None,
            cancellation_reason: None,
            items: Vec::new(),
            metadata: json!({}),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            shipped_at: None,
            delivered_at: None,
            cancelled_at: None,
        };
        let foreign = FulfillmentResponse {
            tenant_id: Uuid::new_v4(),
            carrier: Some("foreign shipment".into()),
            ..row.clone()
        };

        for (projection, status) in [
            (Ok(row.clone()), StatusCode::OK),
            (Ok(foreign), StatusCode::INTERNAL_SERVER_ERROR),
            (
                Err(PortError::unavailable(
                    "test.shipments_offline",
                    "private shipment detail",
                )),
                StatusCode::SERVICE_UNAVAILABLE,
            ),
        ] {
            let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
            let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
            server.shared_insert(events.clone());
            let host = || {
                HostRuntimeContext::new(db.clone())
                    .with_shared_value(events.clone())
                    .with_shared_value(rustok_cart::in_process_cart_storefront_port(
                        db.clone(),
                        Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                    ))
            };
            let provider = Arc::new(ExternalShipments {
                expected_tenant: tenant_id,
                expected_user: user_id,
                projection,
                detail_calls: AtomicUsize::new(0),
                list_calls: AtomicUsize::new(0),
            });
            let cached = attach_commerce_provider_registries(host(), &server).unwrap();
            let mut extensions = ModuleRuntimeExtensions::default();
            provider.register(&mut extensions);
            let selected = attach_commerce_provider_registries(
                extensions.apply_to_host_runtime(cached),
                &server,
            )
            .unwrap();
            let inherited = attach_commerce_provider_registries(host(), &server).unwrap();
            for (runtime, path, is_list) in [
                (&selected, format!("/admin/fulfillments/{}", row.id), false),
                (
                    &inherited,
                    format!("/admin/fulfillments?order_id={}", row.order_id),
                    true,
                ),
            ] {
                let app = rustok_commerce::controllers::axum_router(runtime)
                    .unwrap()
                    .layer(Extension(TenantContextExtension(tenant.clone())))
                    .layer(Extension(AuthContextExtension(auth.clone())))
                    .layer(Extension(ResolvedRequestLocale {
                        requested_locale: Some("en".into()),
                        effective_locale: "en".into(),
                    }));
                let response = app
                    .oneshot(Request::get(path).body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                let actual = response.status();
                let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(actual, status, "{body}");
                if status == StatusCode::OK {
                    let item = if is_list { &body["data"][0] } else { &body };
                    assert_eq!(item["id"], json!(row.id));
                    assert_eq!(item["carrier"], "external shipment");
                } else {
                    assert!(!body.to_string().contains("foreign shipment"));
                    assert!(!body.to_string().contains("private shipment detail"));
                }
            }
            assert_eq!(provider.detail_calls.load(Ordering::Relaxed), 1);
            assert_eq!(provider.list_calls.load(Ordering::Relaxed), 1);
        }
    }
}

mod shipping_option_commands {
    use super::*;
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use rustok_api::{
        AuthContext, AuthContextExtension, Permission, PortContext, PortError,
        ResolvedRequestLocale, TenantContext, TenantContextExtension,
    };
    use rustok_fulfillment_ports::{
        CreateAdminShippingOptionRequest, DeactivateAdminShippingOptionRequest,
        ReactivateAdminShippingOptionRequest, ShippingOptionAdminCommandBinding,
        ShippingOptionAdminCommandPort, ShippingOptionResponse, UpdateAdminShippingOptionRequest,
    };
    use serde_json::{Value, json};
    use tower::ServiceExt;
    use uuid::Uuid;

    struct Writer {
        tenant_id: Uuid,
        result: Result<ShippingOptionResponse, PortError>,
        calls: AtomicUsize,
    }

    impl Writer {
        fn run(
            &self,
            context: PortContext,
            permission: Permission,
            command: &str,
            id: Option<Uuid>,
            active: Option<bool>,
        ) -> Result<ShippingOptionResponse, PortError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            assert_eq!(context.tenant_id, self.tenant_id.to_string());
            assert_eq!(context.idempotency_key.as_deref(), Some(command));
            assert_eq!(context.deadline_ms, Some(2_000));
            assert!(context.claims.contains(&permission.to_string()));
            let mut row = self.result.clone()?;
            if let Some(id) = id {
                assert_eq!(row.id, id);
            }
            if let Some(active) = active {
                row.active = active;
            }
            Ok(row)
        }
    }

    #[async_trait::async_trait]
    impl ShippingOptionAdminCommandPort for Writer {
        async fn create_shipping_option(
            &self,
            context: PortContext,
            request: CreateAdminShippingOptionRequest,
        ) -> Result<ShippingOptionResponse, PortError> {
            assert_eq!(request.input.translations[0].locale, "en");
            self.run(
                context,
                Permission::FULFILLMENTS_CREATE,
                "create",
                None,
                Some(true),
            )
        }

        async fn update_shipping_option(
            &self,
            context: PortContext,
            request: UpdateAdminShippingOptionRequest,
        ) -> Result<ShippingOptionResponse, PortError> {
            self.run(
                context,
                Permission::FULFILLMENTS_UPDATE,
                "update",
                Some(request.shipping_option_id),
                None,
            )
        }

        async fn deactivate_shipping_option(
            &self,
            context: PortContext,
            request: DeactivateAdminShippingOptionRequest,
        ) -> Result<ShippingOptionResponse, PortError> {
            self.run(
                context,
                Permission::FULFILLMENTS_UPDATE,
                "deactivate",
                Some(request.shipping_option_id),
                Some(false),
            )
        }

        async fn reactivate_shipping_option(
            &self,
            context: PortContext,
            request: ReactivateAdminShippingOptionRequest,
        ) -> Result<ShippingOptionResponse, PortError> {
            self.run(
                context,
                Permission::FULFILLMENTS_UPDATE,
                "reactivate",
                Some(request.shipping_option_id),
                Some(true),
            )
        }
    }

    #[tokio::test]
    async fn mounted_shipping_option_commands_use_the_registered_owner_without_local_storage() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        assert!(
            !sea_orm_migration::SchemaManager::new(&db)
                .has_table("shipping_options")
                .await
                .unwrap()
        );
        let tenant = TenantContext {
            id: Uuid::new_v4(),
            name: "External shipping writer".into(),
            slug: "external-shipping-writer".into(),
            domain: None,
            settings: json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        let auth = AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id: tenant.id,
            permissions: vec![
                Permission::FULFILLMENTS_CREATE,
                Permission::FULFILLMENTS_UPDATE,
            ],
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".into(),
        };
        let row = ShippingOptionResponse {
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
            requested_locale: None,
            effective_locale: None,
            available_locales: vec!["en".into()],
            translation_revision: "external".into(),
            translations: vec![],
        };
        for (result, failure) in [
            (Ok(row.clone()), None),
            (
                Ok(ShippingOptionResponse {
                    tenant_id: Uuid::new_v4(),
                    ..row.clone()
                }),
                Some(StatusCode::INTERNAL_SERVER_ERROR),
            ),
            (
                Err(PortError::unavailable(
                    "test.ship_writer_down",
                    "private provider detail",
                )),
                Some(StatusCode::SERVICE_UNAVAILABLE),
            ),
        ] {
            let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
            let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
            server.shared_insert(events.clone());
            let host = HostRuntimeContext::new(db.clone())
                .with_shared_value(events)
                .with_shared_value(rustok_cart::in_process_cart_storefront_port(
                    db.clone(),
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                ));
            let cached = attach_commerce_provider_registries(host, &server).unwrap();
            let writer = Arc::new(Writer {
                tenant_id: tenant.id,
                result,
                calls: AtomicUsize::new(0),
            });
            let mut extensions = ModuleRuntimeExtensions::default();
            let binding = extensions.get_or_insert_with(ShippingOptionAdminCommandBinding::default);
            binding.register(writer.clone()).unwrap();
            assert_eq!(
                binding.register(writer.clone()).unwrap_err().code,
                "fulfillment.shipping_option_writer_already_registered",
            );
            let runtime = attach_commerce_provider_registries(
                extensions.apply_to_host_runtime(cached),
                &server,
            )
            .unwrap();
            let app = rustok_commerce::controllers::axum_router(&runtime)
                .unwrap()
                .layer(Extension(TenantContextExtension(tenant.clone())))
                .layer(Extension(AuthContextExtension(auth.clone())))
                .layer(Extension(ResolvedRequestLocale {
                    requested_locale: Some("en".into()),
                    effective_locale: "en".into(),
                }));
            let base = "/admin/shipping-options";
            let path = format!("{base}/{}", row.id);
            for (method, endpoint, command, payload, success, active) in [
                (
                    "POST",
                    base.to_string(),
                    "create",
                    json!({"translations": [{"locale": "en", "name": "External"}],
                        "currency_code": "EUR", "amount": "7.50", "metadata": {}}),
                    StatusCode::CREATED,
                    true,
                ),
                (
                    "POST",
                    path.clone(),
                    "update",
                    json!({}),
                    StatusCode::OK,
                    true,
                ),
                (
                    "POST",
                    format!("{path}/deactivate"),
                    "deactivate",
                    Value::Null,
                    StatusCode::OK,
                    false,
                ),
                (
                    "POST",
                    format!("{path}/reactivate"),
                    "reactivate",
                    Value::Null,
                    StatusCode::OK,
                    true,
                ),
            ] {
                let request = Request::builder()
                    .method(method)
                    .uri(endpoint)
                    .header("idempotency-key", command)
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap();
                let response = app.clone().oneshot(request).await.unwrap();
                let status = response.status();
                let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(status, failure.unwrap_or(success), "{body}");
                if failure.is_none() {
                    assert_eq!(body["id"], json!(row.id));
                    assert_eq!(body["active"], json!(active));
                } else {
                    assert!(!body.to_string().contains("External delivery"));
                    assert!(!body.to_string().contains("private provider detail"));
                }
            }
            assert_eq!(writer.calls.load(Ordering::Relaxed), 4);
        }
    }
}
