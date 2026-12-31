#![cfg(feature = "mod-cart")]

mod support;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_core::ModuleRegistry;
use rustok_fulfillment_ports::{
    ListAllShippingOptionProjectionsRequest, ListShippingOptionProjectionsRequest,
    ReadShippingOptionProjectionRequest, ShippingOptionAdminReadPort, ShippingOptionReadBinding,
    ShippingOptionReadPort, ShippingOptionResponse,
};
use rustok_server::{
    common::settings::RustokSettings,
    services::{
        module_event_dispatcher::build_shared_runtime_extensions_with_host_providers,
        server_runtime_context::ServerRuntimeContext,
    },
};
use sea_orm::Database;
use std::sync::Arc;
use uuid::Uuid;

struct ExternalReader;

#[async_trait::async_trait]
impl ShippingOptionReadPort for ExternalReader {
    async fn list_shipping_option_projections(
        &self,
        _: PortContext,
        _: ListShippingOptionProjectionsRequest,
    ) -> Result<Vec<ShippingOptionResponse>, PortError> {
        Ok(vec![])
    }
    async fn read_shipping_option_projection(
        &self,
        _: PortContext,
        _: ReadShippingOptionProjectionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        Err(PortError::not_found(
            "external.option_missing",
            "External option is missing",
        ))
    }
}
#[async_trait::async_trait]
impl ShippingOptionAdminReadPort for ExternalReader {
    async fn list_all_shipping_option_projections(
        &self,
        _: PortContext,
        _: ListAllShippingOptionProjectionsRequest,
    ) -> Result<Vec<ShippingOptionResponse>, PortError> {
        Ok(vec![])
    }
}

#[tokio::test]
async fn cart_uses_the_host_selected_fulfillment_reader_without_local_tables() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let settings = RustokSettings::default();
    let runtime = ServerRuntimeContext::new(db, settings.clone());
    let reader: Arc<dyn ShippingOptionReadPort> = Arc::new(ExternalReader);
    runtime.shared_insert(ShippingOptionReadBinding {
        storefront: reader.clone(),
        admin: Arc::new(ExternalReader),
    });
    let registry = ModuleRegistry::new()
        .register(rustok_index::IndexModule)
        .register(rustok_cart::CartModule)
        .register(rustok_fulfillment::FulfillmentModule);
    let extensions = build_shared_runtime_extensions_with_host_providers(
        &registry,
        &settings,
        runtime,
        support::test_auth_config(),
    )
    .expect("host must compose Cart with its selected reader");
    let shipping = extensions
        .get::<rustok_cart::CartShippingRuntime>()
        .unwrap();
    assert!(Arc::ptr_eq(&shipping.reader(), &reader));
    assert!(extensions.contains::<Arc<dyn rustok_cart::CartStorefrontPort>>());
    assert!(
        extensions
            .get::<Option<Arc<dyn rustok_cart::StorefrontCheckoutAdmissionPort>>>()
            .unwrap()
            .is_some()
    );
    assert!(
        extensions
            .get::<Option<Arc<dyn rustok_cart::CartPromotionPort>>>()
            .unwrap()
            .is_some()
    );
    let binding = extensions.get::<ShippingOptionReadBinding>().unwrap();
    assert!(Arc::ptr_eq(&binding.storefront, &reader));
}

#[tokio::test]
async fn missing_fulfillment_does_not_install_a_local_cart_shipping_reader() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let settings = RustokSettings::default();
    let runtime = ServerRuntimeContext::new(db, settings.clone());
    // A preconfigured adapter must not reactivate an owner absent from this host.
    runtime.shared_insert(ShippingOptionReadBinding {
        storefront: Arc::new(ExternalReader),
        admin: Arc::new(ExternalReader),
    });
    let registry = ModuleRegistry::new()
        .register(rustok_index::IndexModule)
        .register(rustok_cart::CartModule);
    let extensions = build_shared_runtime_extensions_with_host_providers(
        &registry,
        &settings,
        runtime,
        support::test_auth_config(),
    )
    .expect("cart registration must not require a native shipping reader");
    assert!(extensions.get::<ShippingOptionReadBinding>().is_none());
    let shipping = extensions
        .get::<rustok_cart::CartShippingRuntime>()
        .unwrap();
    let error = shipping
        .reader()
        .read_shipping_option_projection(
            PortContext::new(
                Uuid::new_v4().to_string(),
                PortActor::service("cart"),
                "en",
                "cart-test",
            ),
            ReadShippingOptionProjectionRequest {
                shipping_option_id: Uuid::new_v4(),
                requested_locale: None,
                tenant_default_locale: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "cart.fulfillment_unavailable");
    assert!(extensions.contains::<Arc<dyn rustok_cart::CartStorefrontPort>>());
}

struct ExternalCheckoutAdmission;

#[async_trait::async_trait]
impl rustok_cart::StorefrontCheckoutAdmissionPort for ExternalCheckoutAdmission {
    async fn admit_storefront_checkout_cart(
        &self,
        _: PortContext,
        _: Uuid,
    ) -> Result<Box<dyn rustok_cart::AdmittedStorefrontCheckoutCart>, PortError> {
        Err(PortError::unavailable(
            "external.cart_admission",
            "Selected test admission",
        ))
    }
}

#[tokio::test]
async fn host_retains_selected_cart_checkout_admission_and_explicit_withdrawal() {
    type Admission = Arc<dyn rustok_cart::StorefrontCheckoutAdmissionPort>;
    for withdrawn in [false, true] {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let settings = RustokSettings::default();
        let runtime = ServerRuntimeContext::new(db, settings.clone());
        let selected: Admission = Arc::new(ExternalCheckoutAdmission);
        runtime.shared_insert(selected.clone());
        if withdrawn {
            runtime.shared_insert(None::<Admission>);
        }
        let registry = ModuleRegistry::new()
            .register(rustok_index::IndexModule)
            .register(rustok_cart::CartModule);
        let extensions = build_shared_runtime_extensions_with_host_providers(
            &registry,
            &settings,
            runtime,
            support::test_auth_config(),
        )
        .expect("Cart native host composition");
        let binding = extensions
            .get::<Option<Admission>>()
            .expect("explicit selection slot");
        if withdrawn {
            assert!(
                binding.is_none(),
                "withdrawal must override the bare selected binding"
            );
        } else {
            assert!(Arc::ptr_eq(binding.as_ref().unwrap(), &selected));
        }
    }
}

struct ExternalPromotion;
#[async_trait::async_trait]
impl rustok_cart::CartPromotionPort for ExternalPromotion {
    async fn read_cart_promotion_preview(
        &self,
        _: PortContext,
        _: rustok_cart::CartPromotionRequest,
    ) -> Result<rustok_cart::CartPromotionPreview, PortError> {
        Err(PortError::unavailable(
            "external.promotion",
            "selected test promotion",
        ))
    }
    async fn apply_cart_promotion(
        &self,
        _: PortContext,
        _: rustok_cart::CartPromotionRequest,
    ) -> Result<rustok_cart::CartResponse, PortError> {
        Err(PortError::unavailable(
            "external.promotion",
            "selected test promotion",
        ))
    }
}

#[tokio::test]
async fn host_retains_selected_promotion_and_masks_stale_or_withdrawn_owner() {
    type Promotion = Arc<dyn rustok_cart::CartPromotionPort>;
    type Storefront = Arc<dyn rustok_cart::CartStorefrontPort>;
    for (installed, withdrawn) in [(true, false), (true, true), (false, false)] {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let settings = RustokSettings::default();
        let selected_storefront: Storefront =
            rustok_cart::CartShippingRuntime::default().storefront_port(db.clone());
        let runtime = ServerRuntimeContext::new(db, settings.clone());
        let selected: Promotion = Arc::new(ExternalPromotion);
        runtime.shared_insert(selected.clone());
        runtime.shared_insert(selected_storefront.clone());
        if withdrawn {
            runtime.shared_insert(None::<Promotion>);
            runtime.shared_insert(None::<Storefront>);
        }
        let registry = ModuleRegistry::new().register(rustok_index::IndexModule);
        let registry = if installed {
            registry.register(rustok_cart::CartModule)
        } else {
            registry
        };
        let extensions = build_shared_runtime_extensions_with_host_providers(
            &registry,
            &settings,
            runtime,
            support::test_auth_config(),
        )
        .expect("Cart promotion host composition");
        let binding = extensions
            .get::<Option<Promotion>>()
            .expect("selection slot");
        let storefront = extensions
            .get::<Option<Storefront>>()
            .expect("storefront selection slot");
        if installed && !withdrawn {
            assert!(Arc::ptr_eq(binding.as_ref().unwrap(), &selected));
            assert!(Arc::ptr_eq(
                storefront.as_ref().unwrap(),
                &selected_storefront
            ));
        } else {
            assert!(binding.is_none());
            assert!(storefront.is_none());
        }
    }
}
