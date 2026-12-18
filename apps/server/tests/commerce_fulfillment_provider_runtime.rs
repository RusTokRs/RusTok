#![cfg(all(feature = "mod-commerce", feature = "mod-fulfillment"))]

use std::sync::Arc;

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
