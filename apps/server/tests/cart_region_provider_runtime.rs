#![cfg(feature = "mod-cart")]

mod support;
use rustok_api::{PortActor, PortContext};
use rustok_cart::{CartRegionPolicyFuture, CartRegionTaxPolicyRuntime, CartShippingRuntime};
use rustok_core::ModuleRegistry;
use rustok_region::{RegionTaxPolicy, RegionTaxPolicyProjection, RegionTaxPolicyReadRequest};
use rustok_server::{
    common::settings::RustokSettings,
    services::{
        module_event_dispatcher::build_shared_runtime_extensions_with_host_providers,
        server_runtime_context::ServerRuntimeContext,
    },
};
use sea_orm::{Database, DatabaseTransaction, TransactionTrait};
use uuid::Uuid;

fn selected_reader<'a>(
    _: &'a DatabaseTransaction,
    context: PortContext,
    request: RegionTaxPolicyReadRequest,
) -> CartRegionPolicyFuture<'a> {
    Box::pin(async move {
        Ok(Some(RegionTaxPolicyProjection {
            tenant_id: Uuid::parse_str(&context.tenant_id).unwrap(),
            region_id: request.region_id,
            channel_id: request.channel_id,
            policy: RegionTaxPolicy {
                provider_id: None,
                channel_provider_id: None,
                tax_rate: "7".parse().unwrap(),
                tax_included: false,
                country_rules: vec![],
            },
        }))
    })
}

#[tokio::test]
async fn cart_composition_selects_region_transaction_reader_without_owner_tables() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let settings = RustokSettings::default();
    let runtime = ServerRuntimeContext::new(db.clone(), settings.clone());
    runtime.shared_insert(CartRegionTaxPolicyRuntime::new(selected_reader));
    let registry = ModuleRegistry::new()
        .register(rustok_index::IndexModule)
        .register(rustok_cart::CartModule)
        .register(rustok_region::RegionModule);
    let extensions = build_shared_runtime_extensions_with_host_providers(
        &registry,
        &settings,
        runtime,
        support::test_auth_config(),
    )
    .unwrap();
    let cart = extensions.get::<CartShippingRuntime>().unwrap();
    let tx = db.begin().await.unwrap();
    let tenant_id = Uuid::new_v4();
    let region_id = Uuid::new_v4();
    let projection = cart
        .region_tax_policy()
        .read_in(
            &tx,
            PortContext::new(
                tenant_id.to_string(),
                PortActor::service("cart"),
                "en",
                "cart-region-test",
            ),
            RegionTaxPolicyReadRequest {
                region_id,
                channel_id: None,
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(projection.tenant_id, tenant_id);
    assert_eq!(projection.region_id, region_id);
    assert_eq!(projection.policy.tax_rate.to_string(), "7");
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn absent_region_owner_cannot_be_revived_by_stale_native_reader() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let settings = RustokSettings::default();
    let runtime = ServerRuntimeContext::new(db.clone(), settings.clone());
    runtime.shared_insert(CartRegionTaxPolicyRuntime::new(selected_reader));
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
    let cart = extensions.get::<CartShippingRuntime>().unwrap();
    let tx = db.begin().await.unwrap();
    let error = cart
        .region_tax_policy()
        .read_in(
            &tx,
            PortContext::new(
                Uuid::new_v4().to_string(),
                PortActor::service("cart"),
                "en",
                "cart-region-test",
            ),
            RegionTaxPolicyReadRequest {
                region_id: Uuid::new_v4(),
                channel_id: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "cart.region_policy_unavailable");
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn selected_region_transaction_absence_does_not_reactivate_registered_native_owner() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let settings = RustokSettings::default();
    let runtime = ServerRuntimeContext::new(db.clone(), settings.clone());
    runtime.shared_insert(CartRegionTaxPolicyRuntime::new(selected_reader));
    runtime.shared_insert::<Option<CartRegionTaxPolicyRuntime>>(None);
    let registry = ModuleRegistry::new()
        .register(rustok_index::IndexModule)
        .register(rustok_cart::CartModule)
        .register(rustok_region::RegionModule);
    let extensions = build_shared_runtime_extensions_with_host_providers(
        &registry,
        &settings,
        runtime,
        support::test_auth_config(),
    )
    .unwrap();
    let tx = db.begin().await.unwrap();
    let error = extensions
        .get::<CartShippingRuntime>()
        .unwrap()
        .region_tax_policy()
        .read_in(
            &tx,
            PortContext::new(
                Uuid::new_v4().to_string(),
                PortActor::service("cart"),
                "en",
                "explicit-region-absence",
            ),
            RegionTaxPolicyReadRequest {
                region_id: Uuid::new_v4(),
                channel_id: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "cart.region_policy_unavailable");
    tx.rollback().await.unwrap();
}
