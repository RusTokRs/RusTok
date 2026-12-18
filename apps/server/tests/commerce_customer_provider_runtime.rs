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

struct CustomerProvider;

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
        _: PortContext,
        _: CustomerUserProjectionRequest,
    ) -> Result<CustomerResponse, PortError> {
        unreachable!("composition must not call the provider")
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

    let server_provider: CustomerBinding = Arc::new(CustomerProvider);
    server.shared_insert(server_provider.clone());
    let inherited = attach_commerce_provider_registries(host(&db), &server).unwrap();
    assert!(Arc::ptr_eq(
        &inherited.shared_get::<CustomerBinding>().unwrap(),
        &server_provider
    ));

    let host_provider: CustomerBinding = Arc::new(CustomerProvider);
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
