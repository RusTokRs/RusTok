#![cfg(feature = "mod-cart")]

mod support;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_cart::CartShippingRuntime;
use rustok_core::ModuleRegistry;
use rustok_server::{
    common::settings::RustokSettings,
    services::{
        module_event_dispatcher::build_shared_runtime_extensions_with_host_providers,
        server_runtime_context::ServerRuntimeContext,
    },
};
use rustok_tax_ports::{
    TaxCalculationInput, TaxCalculationPort, TaxCalculationResult, TaxPolicySnapshot,
};
use sea_orm::Database;
use std::sync::Arc;
use uuid::Uuid;

struct SelectedTax;
#[async_trait::async_trait]
impl TaxCalculationPort for SelectedTax {
    async fn calculate_tax(
        &self,
        _: PortContext,
        _: TaxCalculationInput,
    ) -> Result<TaxCalculationResult, PortError> {
        Ok(TaxCalculationResult {
            tax_total: "0".parse().unwrap(),
            tax_included: false,
            lines: vec![],
        })
    }
}

fn request() -> TaxCalculationInput {
    TaxCalculationInput {
        currency_code: "USD".into(),
        channel_id: None,
        customer_tax_exempt: false,
        policy: TaxPolicySnapshot {
            provider_id: None,
            channel_provider_id: None,
            country_code: None,
            tax_rate: "7".parse().unwrap(),
            tax_included: false,
            country_rules: vec![],
        },
        taxable_amounts: vec![],
    }
}

#[tokio::test]
async fn cart_host_retains_the_selected_tax_provider() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let settings = RustokSettings::default();
    let runtime = ServerRuntimeContext::new(db, settings.clone());
    let selected: Arc<dyn TaxCalculationPort> = Arc::new(SelectedTax);
    runtime.shared_insert(selected.clone());
    let registry = ModuleRegistry::new()
        .register(rustok_index::IndexModule)
        .register(rustok_cart::CartModule)
        .register(rustok_tax::TaxModule);
    let extensions = build_shared_runtime_extensions_with_host_providers(
        &registry,
        &settings,
        runtime,
        support::test_auth_config(),
    )
    .unwrap();
    let cart = extensions.get::<CartShippingRuntime>().unwrap();
    assert!(Arc::ptr_eq(&cart.tax_calculation_port(), &selected));
    assert!(Arc::ptr_eq(
        extensions.get::<Arc<dyn TaxCalculationPort>>().unwrap(),
        &selected
    ));
}

#[tokio::test]
async fn missing_tax_owner_does_not_revive_stale_selected_provider() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let settings = RustokSettings::default();
    let runtime = ServerRuntimeContext::new(db, settings.clone());
    let selected: Arc<dyn TaxCalculationPort> = Arc::new(SelectedTax);
    runtime.shared_insert(selected);
    let registry = ModuleRegistry::new()
        .register(rustok_index::IndexModule)
        .register(rustok_cart::CartModule);
    let extensions = build_shared_runtime_extensions_with_host_providers(
        &registry,
        &settings,
        runtime,
        support::test_auth_config(),
    )
    .unwrap();
    assert!(extensions.get::<Arc<dyn TaxCalculationPort>>().is_none());
    let cart = extensions.get::<CartShippingRuntime>().unwrap();
    let error = cart
        .tax_calculation_port()
        .calculate_tax(
            PortContext::new(
                Uuid::new_v4().to_string(),
                PortActor::service("cart"),
                "en",
                "cart-tax-test",
            )
            .with_deadline(std::time::Duration::from_secs(2)),
            request(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "cart.tax_unavailable");
}

#[tokio::test]
async fn selected_tax_absence_does_not_reactivate_registered_native_owner() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let settings = RustokSettings::default();
    let runtime = ServerRuntimeContext::new(db, settings.clone());
    let stale: Arc<dyn TaxCalculationPort> = Arc::new(SelectedTax);
    runtime.shared_insert(stale);
    runtime.shared_insert::<Option<Arc<dyn TaxCalculationPort>>>(None);
    let registry = ModuleRegistry::new()
        .register(rustok_index::IndexModule)
        .register(rustok_cart::CartModule)
        .register(rustok_tax::TaxModule);
    let extensions = build_shared_runtime_extensions_with_host_providers(
        &registry,
        &settings,
        runtime,
        support::test_auth_config(),
    )
    .unwrap();
    assert!(matches!(
        extensions.get::<Option<Arc<dyn TaxCalculationPort>>>(),
        Some(None)
    ));
    let error = extensions
        .get::<CartShippingRuntime>()
        .unwrap()
        .tax_calculation_port()
        .calculate_tax(
            PortContext::new(
                Uuid::new_v4().to_string(),
                PortActor::service("cart"),
                "en",
                "explicit-tax-absence",
            )
            .with_deadline(std::time::Duration::from_secs(2)),
            request(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "cart.tax_unavailable");
}
