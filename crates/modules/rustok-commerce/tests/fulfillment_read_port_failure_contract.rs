use std::sync::{Arc, Mutex};

use async_graphql::{EmptySubscription, Request as GraphqlRequest, Schema};
use async_trait::async_trait;
use axum::{
    Extension, Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use rust_decimal::Decimal;
use rustok_api::{
    AuthContext, AuthContextExtension, HostRuntimeContext, Permission, PortActorKind, PortContext,
    PortError, PortErrorKind, RequestContext, ResolvedRequestLocale, TenantContext,
    TenantContextExtension, graphql::GraphqlRuntimeInputs,
};
#[cfg(feature = "marketplace-financial")]
use rustok_commerce::MarketplaceFinancialRuntime;
use rustok_commerce::graphql::{CommerceMutation, CommerceQuery};
use rustok_commerce::graphql_runtime::{
    CommerceFulfillmentLifecycleReadRuntime, CommerceOrderReadRuntime,
    CommercePaymentCommandRuntime, CommercePaymentReadRuntime, CommerceShippingOptionReadRuntime,
};
use rustok_fulfillment::{
    FindLatestFulfillmentByOrderProjectionRequest, FulfillmentProjectionPage, FulfillmentReadPort,
    FulfillmentResponse, ListFulfillmentProjectionsRequest, ReadFulfillmentProjectionRequest,
};
use rustok_order::{
    OrderService,
    dto::{CreateOrderInput, CreateOrderLineItemInput, OrderLineFulfillmentRequirement},
};
use rustok_payment::providers::PaymentProviderRegistry;
use rustok_test_utils::{db::setup_test_db, mock_non_durable_event_bus};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

#[path = "support/mod.rs"]
mod support;

#[path = "fulfillment_read_port_failure_contract/checkout_compensation_host.rs"]
mod checkout_compensation_host;
#[path = "fulfillment_read_port_failure_contract/fulfillment_buyer_migration.rs"]
mod fulfillment_buyer_migration;
#[path = "fulfillment_read_port_failure_contract/shipping.rs"]
mod shipping;

type CommerceSchema = Schema<CommerceQuery, CommerceMutation, EmptySubscription>;

const OWNER_SENTINEL: &str = "secret owner connector detail must not escape";

#[derive(Clone)]
struct ScriptedFulfillmentReadPort {
    read_error: Option<PortError>,
    reconciliation_items: Vec<rustok_fulfillment::FulfillmentReconciliationOperation>,
    list_total: u64,
    list_items: Vec<FulfillmentResponse>,
    calls: Arc<Mutex<Vec<RecordedCall>>>,
}

#[derive(Clone, Debug)]
struct RecordedCall {
    operation: &'static str,
    context: PortContext,
}

impl ScriptedFulfillmentReadPort {
    fn failing(error: PortError) -> Self {
        Self {
            read_error: Some(error),
            reconciliation_items: vec![],
            list_total: 0,
            list_items: vec![],
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn recording() -> Self {
        Self {
            read_error: None,
            reconciliation_items: vec![],
            list_total: 0,
            list_items: vec![],
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn record(&self, operation: &'static str, context: PortContext) {
        self.calls
            .lock()
            .expect("scripted fulfillment call lock")
            .push(RecordedCall { operation, context });
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.calls
            .lock()
            .expect("scripted fulfillment call lock")
            .clone()
    }
}

#[async_trait]
impl FulfillmentReadPort for ScriptedFulfillmentReadPort {
    async fn list_reconciliation_operations(
        &self,
        context: PortContext,
        request: rustok_fulfillment::ListFulfillmentReconciliationRequest,
    ) -> Result<Vec<rustok_fulfillment::FulfillmentReconciliationOperation>, PortError> {
        assert_eq!(request.limit, 1);
        self.record("list_reconciliation_operations", context);
        match &self.read_error {
            Some(error) => Err(error.clone()),
            None => Ok(self.reconciliation_items.clone()),
        }
    }

    async fn read_fulfillment_projection(
        &self,
        context: PortContext,
        _request: ReadFulfillmentProjectionRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        self.record("read_fulfillment_projection", context);
        Err(self
            .read_error
            .clone()
            .unwrap_or_else(|| PortError::not_found("test.fulfillment_not_found", OWNER_SENTINEL)))
    }

    async fn list_fulfillment_projections(
        &self,
        context: PortContext,
        _request: ListFulfillmentProjectionsRequest,
    ) -> Result<FulfillmentProjectionPage, PortError> {
        self.record("list_fulfillment_projections", context);
        match self.read_error.clone() {
            Some(error) => Err(error),
            None => Ok(FulfillmentProjectionPage {
                items: self.list_items.clone(),
                total: self.list_total,
            }),
        }
    }

    async fn find_latest_fulfillment_by_order_projection(
        &self,
        context: PortContext,
        _request: FindLatestFulfillmentByOrderProjectionRequest,
    ) -> Result<Option<FulfillmentResponse>, PortError> {
        self.record("find_latest_fulfillment_by_order_projection", context);
        match self.read_error.clone() {
            Some(error) => Err(error),
            None => Ok(None),
        }
    }
}

fn tenant_context(tenant_id: Uuid) -> TenantContext {
    TenantContext {
        id: tenant_id,
        name: "Fulfillment failure contract".to_string(),
        slug: format!("fulfillment-failure-{tenant_id}"),
        domain: None,
        settings: json!({}),
        default_locale: "ru-RU".to_string(),
        is_active: true,
    }
}

fn request_context(tenant_id: Uuid) -> RequestContext {
    RequestContext {
        tenant_id,
        user_id: None,
        correlation_id: "test-correlation-id".to_string(),
        channel_id: None,
        channel_slug: None,
        channel_resolution_source: None,
        locale: "ru-RU".to_string(),
    }
}

fn auth_context(tenant_id: Uuid, user_id: Uuid) -> AuthContext {
    AuthContext {
        user_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![
            Permission::FULFILLMENTS_READ,
            Permission::ORDERS_READ,
            Permission::ORDERS_LIST,
        ],
        client_id: None,
        scopes: Vec::new(),
        grant_type: "direct".to_string(),
    }
}

async fn seed_tenant(db: &DatabaseConnection, tenant_id: Uuid) {
    rustok_test_host::insert_project(
        db,
        tenant_id,
        "Fulfillment failure contract",
        &format!("fulfillment-failure-{tenant_id}"),
        "ru-RU",
        None,
    )
    .await
    .expect("tenant fixture should be inserted");

    enable_module(db, tenant_id, "commerce").await;
}

async fn enable_module(db: &DatabaseConnection, tenant_id: Uuid, slug: &str) {
    rustok_test_host::enable_module(db, tenant_id, slug, serde_json::json!({}))
        .await
        .expect("fixture module should be enabled");
}

// Buyer admission requires the selected effective-policy reader. Reflect only
// the explicit tenant choices seeded by this fixture; never bypass admission.
fn buyer_fixture_policy(
    db: &DatabaseConnection,
) -> rustok_api::module_policy::SharedModuleEffectivePolicyReader {
    struct FixturePolicy(DatabaseConnection);
    #[async_trait::async_trait]
    impl rustok_api::module_policy::ModuleEffectivePolicyReader for FixturePolicy {
        async fn resolve(
            &self,
            tenant_id: Uuid,
        ) -> Result<
            rustok_api::ModuleEffectivePolicyView,
            rustok_api::module_policy::ModuleEffectivePolicyReaderError,
        > {
            use rustok_api::{
                ModuleEffectivePolicyDecisionView, ModuleEffectivePolicySelectionSource,
                ModuleEffectivePolicyView, module_policy::ModuleEffectivePolicyReaderError,
            };
            let mut decisions = Vec::new();
            for slug in ["commerce", "cart"] {
                let enabled = rustok_api::is_tenant_module_enabled(&self.0, tenant_id, slug)
                    .await
                    .map_err(|_| ModuleEffectivePolicyReaderError::Unavailable)?;
                decisions.push(ModuleEffectivePolicyDecisionView {
                    module_slug: slug.into(),
                    enabled,
                    selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                    denial_reasons: vec![],
                    policy_revision: "fixture".into(),
                });
            }
            Ok(ModuleEffectivePolicyView {
                policy_revision: "fixture".into(),
                decisions,
            })
        }
    }
    rustok_api::module_policy::SharedModuleEffectivePolicyReader(Arc::new(FixturePolicy(
        db.clone(),
    )))
}

fn host_runtime(
    db: &DatabaseConnection,
    fulfillment_port: Arc<dyn FulfillmentReadPort>,
) -> HostRuntimeContext {
    let event_bus = mock_non_durable_event_bus();
    let owner =
        rustok_product::ProductCatalogCommandRuntime::in_process(db.clone(), event_bus.clone());
    host_runtime_without_product_commands(db, fulfillment_port, &event_bus)
        .with_shared_value(Some(owner.command_port()))
        .with_shared_value(owner.schema_write_port())
        .with_shared_value(owner.media_maintenance_port())
}

fn host_runtime_without_product_commands(
    db: &DatabaseConnection,
    fulfillment_port: Arc<dyn FulfillmentReadPort>,
    event_bus: &rustok_core::events::TransactionalEventBus,
) -> HostRuntimeContext {
    let owner =
        rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), event_bus.clone());
    host_runtime_without_product_runtime(db, fulfillment_port, event_bus)
        .with_shared_value(Some(crate::product_reference::transaction()))
        .with_shared_value(Some(
            rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                crate::product_reference::transaction(),
                event_bus.clone(),
            ),
        ))
        .with_shared_value(Some(
            rustok_inventory::shipment_stock::in_process_inventory_shipment_port(
                crate::product_reference::transaction(),
                db.clone(),
                event_bus.clone(),
            ),
        ))
        .with_shared_value(Some(
            rustok_inventory::return_restock::in_process_return_restock_port(
                crate::product_reference::transaction(),
                db.clone(),
                event_bus.clone(),
            ),
        ))
        .with_shared_value(support::fulfillment_admin_command_runtime(
            db.clone(),
            rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider(),
            rustok_order::in_process_order_read_port(db.clone(), event_bus.clone()),
            Some(
                rustok_inventory::shipment_stock::in_process_inventory_shipment_port(
                    crate::product_reference::transaction(),
                    db.clone(),
                    event_bus.clone(),
                ),
            ),
        ))
        .with_shared_value(Some(owner.read_port()))
        .with_shared_value(Some(owner.storefront_detail_read_port()))
        .with_shared_value(owner.storefront_http_read_port())
        .with_shared_value(owner.schema_read_port())
}

fn host_runtime_without_product_runtime(
    db: &DatabaseConnection,
    fulfillment_port: Arc<dyn FulfillmentReadPort>,
    event_bus: &rustok_core::events::TransactionalEventBus,
) -> HostRuntimeContext {
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(Some(
            rustok_test_utils::locale_policy::fixture_channel_locale_read_policy(),
        ))
        .with_shared_value(event_bus.clone());
    #[cfg(feature = "marketplace-financial")]
    let host = {
        let allocation =
            rustok_marketplace_allocation::in_process_marketplace_allocation_runtime(db.clone());
        let commission = Arc::new(
            rustok_marketplace_commission::MarketplaceCommissionService::new(
                db.clone(),
                allocation.read_port(),
            ),
        );
        let ledger = Arc::new(rustok_marketplace_balance::MarketplaceLedgerService::new(
            db.clone(),
            commission.clone(),
        ));
        let financial = rustok_marketplace::in_process_marketplace_financial_provider_runtime(
            commission.clone(),
            ledger.clone(),
        );
        host.with_shared_value(MarketplaceFinancialRuntime::from_selected_ports(
            allocation.command_port(),
            commission,
            ledger,
            financial,
        ))
    };
    let payment_provider_registry = PaymentProviderRegistry::with_manual_provider();
    let cart = crate::support::native_cart_shipping_runtime(db.clone());
    let product =
        rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), event_bus.clone());
    let pricing = rustok_pricing::in_process_pricing_read_port(
        db.clone(),
        event_bus.clone(),
        product.clone(),
        Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )),
        Some(rustok_region::in_process_region_read_port(db.clone())),
    );
    let inventory = rustok_inventory::in_process_inventory_checkout_ports(
        crate::product_reference::availability(db),
        db.clone(),
        event_bus.clone(),
    );
    host.with_shared_value(payment_provider_registry.clone())
        .with_shared_value(rustok_payment::in_process_checkout_payment_admission_fence_port())
        .with_shared_value(rustok_cart::in_process_cart_checkout_transaction_port())
        .with_shared_value(Arc::new(rustok_payment::InProcessCheckoutPaymentExecutionPort::with_provider_registry(db.clone(),payment_provider_registry.clone(), rustok_commerce::checkout_execution_admission_port(db.clone()))) as Arc<dyn rustok_payment_ports::CheckoutPaymentExecutionPort>)
        .with_shared_value(Some(pricing))
        .with_shared_value(Some(inventory.availability_port()))
        .with_shared_value(cart.storefront_port(db.clone()))
        .with_shared_value(cart.storefront_checkout_admission_port(db.clone()))
        .with_shared_value(cart)
        .with_shared_value(CommercePaymentReadRuntime::new(rustok_payment_ports::PaymentAdminReadRuntime::new(rustok_payment::in_process_payment_admin_read_port(db.clone())), rustok_payment_ports::PaymentOrderReadRuntime::new(rustok_payment::in_process_payment_order_read_port(db.clone())), rustok_payment_ports::PaymentCartReadRuntime::new(rustok_payment::in_process_payment_cart_read_port(db.clone()))))
        .with_shared_value((|db: sea_orm::DatabaseConnection, registry: rustok_payment::providers::PaymentProviderRegistry| {
            rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime::new(
                rustok_payment_ports::PaymentCollectionRuntime::new(rustok_payment::in_process_payment_collection_port(db.clone())),
                rustok_payment_ports::PaymentAdminCollectionCommandRuntime::new(rustok_payment::in_process_payment_admin_collection_command_port(db.clone(), registry.clone(), rustok_commerce::checkout_execution_admission_port(db.clone()))),
                rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(rustok_payment::in_process_payment_admin_refund_command_port(db, registry)),
            )
        })(
            db.clone(),
            payment_provider_registry.clone(),
        ))
        .with_shared_value(rustok_payment_ports::PaymentAdminReadRuntime::new(rustok_payment::in_process_payment_admin_read_port(db.clone())))
        .with_shared_value(CommerceShippingOptionReadRuntime::new(
            rustok_fulfillment::in_process_shipping_option_read_port(db.clone()),
            rustok_fulfillment::in_process_shipping_option_admin_read_port(db.clone()),
        ))
        .with_shared_value(
            rustok_fulfillment_ports::ShippingOptionAdminCommandRuntime::new(
                rustok_fulfillment::in_process_shipping_option_admin_command_port(db.clone()),
            ),
        )
        .with_shared_value(CommerceFulfillmentLifecycleReadRuntime::new(
            fulfillment_port,
        ))
        .with_shared_value(support::fulfillment_admin_command_runtime(
            db.clone(), rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider(),
            rustok_order::in_process_order_read_port(db.clone(), event_bus.clone()), None,
        ))
        .with_shared_value(rustok_fulfillment::in_process_checkout_fulfillment_execution_port(db.clone()))
        .with_shared_value(rustok_order::in_process_checkout_order_payment_settlement_port(db.clone(), event_bus.clone(), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy())))))
        .with_shared_value(rustok_order::in_process_checkout_order_projection_read_port(db.clone(), event_bus.clone(), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy())))))
        .with_shared_value(rustok_order::in_process_checkout_order_lifecycle_binding(db.clone(), event_bus.clone(), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy())))))
        .with_shared_value(rustok_fulfillment_ports::FulfillmentAdminCreateCommandRuntime::new(
            rustok_fulfillment::in_process_fulfillment_admin_create_command_port(
                db.clone(), rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider(),
            ),
        ))
        .with_shared_value(CommerceOrderReadRuntime::new(rustok_order::in_process_order_read_port(
            db.clone(),
            event_bus.clone(),
        )))
        .with_shared_value(rustok_order_ports::OrderAdminCommandRuntime::new(rustok_order::in_process_order_admin_command_port_with_runtime(db.clone(), event_bus.clone(), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))))
        .with_shared_value(rustok_order_ports::OrderPostOrderCommandRuntime::new(rustok_order::in_process_order_post_order_command_port(db.clone(), event_bus.clone())))
        .with_shared_value(rustok_payment_ports::PaymentOrderReadRuntime::new(rustok_payment::in_process_payment_order_read_port(db.clone())))
        .with_shared_value(rustok_payment_ports::PaymentCartReadRuntime::new(rustok_payment::in_process_payment_cart_read_port(db.clone())))
}

fn graphql_schema(
    db: &DatabaseConnection,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: AuthContext,
    fulfillment_port: Arc<dyn FulfillmentReadPort>,
) -> CommerceSchema {
    graphql_schema_with_host(
        db,
        tenant,
        request_context,
        auth,
        host_runtime(db, fulfillment_port.clone()).with_shared_value(
            CommerceFulfillmentLifecycleReadRuntime::from_module_reader(fulfillment_port),
        ),
    )
}

fn graphql_schema_with_host(
    db: &DatabaseConnection,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: AuthContext,
    host: HostRuntimeContext,
) -> CommerceSchema {
    let runtime_inputs = GraphqlRuntimeInputs::new(host);
    let runtime_data = rustok_commerce::graphql_runtime::attach_schema_data(&runtime_inputs)
        .expect("commerce GraphQL runtime data should compose");

    Schema::build(
        CommerceQuery,
        CommerceMutation::default(),
        EmptySubscription,
    )
    .data(db.clone())
    .data(mock_non_durable_event_bus())
    .data(tenant)
    .data(request_context)
    .data(auth)
    .data(runtime_data)
    .finish()
}

#[tokio::test]
async fn commerce_graphql_requires_host_selected_payment_reads_and_commands() {
    use rustok_commerce::graphql_runtime::{CommerceGraphqlRuntimeError, attach_schema_data};

    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let registry = PaymentProviderRegistry::with_manual_provider();
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(Some(
            rustok_test_utils::locale_policy::fixture_channel_locale_read_policy(),
        ))
        .with_shared_value(registry);
    let inputs = GraphqlRuntimeInputs::new(host.clone());
    assert!(matches!(
        attach_schema_data(&inputs),
        Err(CommerceGraphqlRuntimeError::MissingHostDependency(
            "CommercePaymentReadRuntime"
        ))
    ));

    let inputs =
        GraphqlRuntimeInputs::new(host.with_shared_value(CommercePaymentReadRuntime::new(
            rustok_payment_ports::PaymentAdminReadRuntime::new(
                rustok_payment::in_process_payment_admin_read_port(db.clone()),
            ),
            rustok_payment_ports::PaymentOrderReadRuntime::new(
                rustok_payment::in_process_payment_order_read_port(db.clone()),
            ),
            rustok_payment_ports::PaymentCartReadRuntime::new(
                rustok_payment::in_process_payment_cart_read_port(db),
            ),
        )));
    assert!(matches!(
        attach_schema_data(&inputs),
        Err(CommerceGraphqlRuntimeError::MissingHostDependency(
            "CommercePaymentCommandRuntime"
        ))
    ));
}

#[tokio::test]
async fn commerce_graphql_requires_host_selected_cart_port() {
    use rustok_commerce::graphql_runtime::{CommerceGraphqlRuntimeError, attach_schema_data};

    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let registry = PaymentProviderRegistry::with_manual_provider();
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(Some(
            rustok_test_utils::locale_policy::fixture_channel_locale_read_policy(),
        ))
        .with_shared_value(registry.clone())
        .with_shared_value(CommercePaymentReadRuntime::new(
            rustok_payment_ports::PaymentAdminReadRuntime::new(
                rustok_payment::in_process_payment_admin_read_port(db.clone()),
            ),
            rustok_payment_ports::PaymentOrderReadRuntime::new(
                rustok_payment::in_process_payment_order_read_port(db.clone()),
            ),
            rustok_payment_ports::PaymentCartReadRuntime::new(
                rustok_payment::in_process_payment_cart_read_port(db.clone()),
            ),
        ))
        .with_shared_value(
            (|db: sea_orm::DatabaseConnection,
              registry: rustok_payment::providers::PaymentProviderRegistry| {
                rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime::new(
                    rustok_payment_ports::PaymentCollectionRuntime::new(
                        rustok_payment::in_process_payment_collection_port(db.clone()),
                    ),
                    rustok_payment_ports::PaymentAdminCollectionCommandRuntime::new(
                        rustok_payment::in_process_payment_admin_collection_command_port(
                            db.clone(),
                            registry.clone(),
                            rustok_commerce::checkout_execution_admission_port(db.clone()),
                        ),
                    ),
                    rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
                        rustok_payment::in_process_payment_admin_refund_command_port(db, registry),
                    ),
                )
            })(db, registry),
        );
    assert!(matches!(
        attach_schema_data(&GraphqlRuntimeInputs::new(host)),
        Err(CommerceGraphqlRuntimeError::MissingHostDependency(
            "CartStorefrontPort"
        ))
    ));
}

#[tokio::test]
async fn commerce_http_does_not_require_native_payment_provider_registry() {
    use rustok_commerce::controllers::{CommerceControllerError, axum_router};

    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let host = HostRuntimeContext::new(db).with_shared_value(mock_non_durable_event_bus());
    assert!(matches!(
        axum_router(&host),
        Err(CommerceControllerError::MissingHostDependency(
            "CartStorefrontPort"
        ))
    ));
}

#[tokio::test]
async fn commerce_http_does_not_mount_without_a_selected_cart_storefront_port() {
    use rustok_commerce::controllers::{CommerceControllerError, axum_router};

    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let host = HostRuntimeContext::new(db)
        .with_shared_value(mock_non_durable_event_bus())
        .with_shared_value(PaymentProviderRegistry::with_manual_provider());
    assert!(matches!(
        axum_router(&host),
        Err(CommerceControllerError::MissingHostDependency(
            "CartStorefrontPort"
        ))
    ));
}

#[tokio::test]
async fn commerce_http_requires_host_selected_product_commands() {
    use rustok_commerce::controllers::{CommerceControllerError, axum_router};

    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let event_bus = mock_non_durable_event_bus();
    let host = host_runtime_without_product_commands(
        &db,
        Arc::new(ScriptedFulfillmentReadPort::recording()),
        &event_bus,
    );
    assert!(matches!(
        axum_router(&host),
        Err(CommerceControllerError::MissingHostDependency(
            "ProductCatalogCommandPort"
        ))
    ));
    let owner = rustok_product::ProductCatalogCommandRuntime::in_process(db, event_bus);
    let legacy = host.clone().with_shared_value(owner.clone());
    assert!(matches!(
        axum_router(&legacy),
        Err(CommerceControllerError::MissingHostDependency(
            "ProductCatalogCommandPort"
        ))
    ));
    let host = host.with_shared_value(Some(owner.command_port()));
    assert!(axum_router(&host).is_ok());
}

#[tokio::test]
async fn public_product_command_binding_can_mount_without_concrete_command_runtime() {
    use rustok_product_ports::ProductCatalogCommandPort;
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let events = mock_non_durable_event_bus();
    let host = host_runtime_without_product_runtime(
        &db,
        Arc::new(ScriptedFulfillmentReadPort::recording()),
        &events,
    );
    let read = rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events.clone());
    let owner = rustok_product::ProductCatalogCommandRuntime::in_process(db.clone(), events);
    let selected = host
        .clone()
        .with_shared_value(Some(read.read_port()))
        .with_shared_value(Some(read.storefront_detail_read_port()))
        .with_shared_value(read.schema_read_port())
        .with_shared_value(Some(owner.command_port()))
        .with_shared_value(owner.schema_write_port());
    assert!(rustok_commerce::controllers::axum_router(&selected).is_ok());
    assert!(
        rustok_commerce::graphql_runtime::attach_schema_data(&GraphqlRuntimeInputs::new(selected))
            .is_ok()
    );
    let absent = host.with_shared_value(None::<Arc<dyn ProductCatalogCommandPort>>);
    assert!(rustok_commerce::controllers::axum_router(&absent).is_ok());
    assert!(
        rustok_commerce::graphql_runtime::attach_schema_data(&GraphqlRuntimeInputs::new(absent))
            .is_ok()
    );
}

#[tokio::test]
async fn mounted_product_command_absence_refuses_even_if_request_inputs_have_an_owner() {
    use rustok_product_ports::ProductCatalogCommandPort;
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    enable_module(&db, tenant_id, "product").await;
    let mut auth = auth_context(tenant_id, Uuid::new_v4());
    auth.permissions
        .extend([Permission::PRODUCTS_UPDATE, Permission::PRODUCTS_READ]);
    struct ProductPolicy(Uuid);
    #[async_trait]
    impl rustok_api::module_policy::ModuleEffectivePolicyReader for ProductPolicy {
        async fn resolve(
            &self,
            tenant: Uuid,
        ) -> Result<
            rustok_api::ModuleEffectivePolicyView,
            rustok_api::module_policy::ModuleEffectivePolicyReaderError,
        > {
            assert_eq!(tenant, self.0);
            Ok(rustok_api::ModuleEffectivePolicyView {
                policy_revision: "fixture".into(),
                decisions: ["product", "commerce"]
                    .into_iter()
                    .map(|slug| rustok_api::ModuleEffectivePolicyDecisionView {
                        module_slug: slug.into(),
                        enabled: true,
                        selection_source:
                            rustok_api::ModuleEffectivePolicySelectionSource::TenantOverride,
                        denial_reasons: Vec::new(),
                        policy_revision: "fixture".into(),
                    })
                    .collect(),
            })
        }
    }
    let ordinary = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(
            rustok_api::module_policy::SharedModuleEffectivePolicyReader(Arc::new(ProductPolicy(
                tenant_id,
            ))),
        );
    let absent = ordinary
        .clone()
        .with_shared_value(None::<Arc<dyn ProductCatalogCommandPort>>)
        .with_shared_value(None::<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>)
        .with_shared_value(None::<Arc<dyn rustok_pricing::PricingReadPort>>);
    let product_id = Uuid::new_v4();
    let rest = rest_router_with_host(&absent, tenant_context(tenant_id), auth.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/admin/products/{product_id}/publish"))
                .header("idempotency-key", "absent-owner")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rest.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body: Value =
        serde_json::from_slice(&to_bytes(rest.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(body["code"], "commerce_admin_product_storage_unavailable");
    assert_eq!(body["retryable"], true);
    let runtime_data =
        rustok_commerce::graphql_runtime::attach_schema_data(&GraphqlRuntimeInputs::new(absent))
            .unwrap();
    let schema = Schema::build(
        CommerceQuery,
        CommerceMutation::default(),
        EmptySubscription,
    )
    .data(db.clone())
    .data(mock_non_durable_event_bus())
    .data(tenant_context(tenant_id))
    .data(request_context(tenant_id))
    .data(auth)
    .data(runtime_data)
    .data(GraphqlRuntimeInputs::new(ordinary))
    .finish();
    let response = schema
        .execute(format!(
            r#"mutation {{ publishProduct(id:"{}", idempotencyKey:"absent-owner") {{ id }} }}"#,
            product_id
        ))
        .await;
    assert_eq!(response.errors.len(), 1, "{:?}", response.errors);
    let err = &response.errors[0];
    assert_eq!(err.message, "Product data is temporarily unavailable");
    let extensions = err.extensions.as_ref().unwrap();
    assert_eq!(
        extensions.get("code"),
        Some(&async_graphql::Value::from(
            "PRODUCT_TEMPORARILY_UNAVAILABLE"
        ))
    );
    assert_eq!(
        extensions.get("outcome"),
        Some(&async_graphql::Value::from("unknown"))
    );
    assert_eq!(
        extensions.get("retryable"),
        Some(&async_graphql::Value::from(true))
    );
    for (query, expected) in [
        (
            format!(r#"{{ product(tenantId:"{tenant_id}", id:"{product_id}") {{ id }} }}"#),
            "PRODUCT_TEMPORARILY_UNAVAILABLE",
        ),
        (
            format!(
                r#"{{ adminPricingProduct(tenantId:"{tenant_id}", id:"{product_id}") {{ id }} }}"#
            ),
            "PRICING_TEMPORARILY_UNAVAILABLE",
        ),
    ] {
        let response = schema.execute(query).await;
        assert_eq!(response.errors.len(), 1, "{:?}", response.errors);
        assert_eq!(
            response.errors[0]
                .extensions
                .as_ref()
                .and_then(|e| e.get("code")),
            Some(&async_graphql::Value::from(expected))
        );
    }
}

struct RejectCartContextPatch {
    substitute: std::sync::atomic::AtomicBool,
    inner: Arc<dyn rustok_cart::CartStorefrontPort>,
    calls: Mutex<Vec<(&'static str, Uuid, String)>>,
}

#[async_trait]
impl rustok_cart::CartStorefrontPort for RejectCartContextPatch {
    async fn read_storefront_cart(
        &self,
        context: PortContext,
        request: rustok_cart::CartStorefrontReadRequest,
    ) -> Result<rustok_cart::CartResponse, PortError> {
        self.calls
            .lock()
            .unwrap()
            .push(("read", request.cart_id, context.tenant_id.clone()));
        let mut cart = self.inner.read_storefront_cart(context, request).await?;
        if self.substitute.load(std::sync::atomic::Ordering::SeqCst) {
            cart.id = Uuid::new_v4();
        }
        Ok(cart)
    }

    async fn create_storefront_cart(
        &self,
        _: PortContext,
        _: rustok_cart::CartStorefrontCreateRequest,
    ) -> Result<rustok_cart::CartResponse, PortError> {
        panic!("the context patch must not create a Cart")
    }

    async fn add_storefront_line_item(
        &self,
        _: PortContext,
        _: rustok_cart::CartStorefrontAddLineItemRequest,
    ) -> Result<rustok_cart::CartResponse, PortError> {
        panic!("the context patch must not add a line")
    }

    async fn update_storefront_context(
        &self,
        context: PortContext,
        request: rustok_cart::CartContextUpdateRequest,
    ) -> Result<rustok_cart::CartResponse, PortError> {
        self.calls
            .lock()
            .unwrap()
            .push(("update", request.cart_id, context.tenant_id));
        Err(PortError::unavailable(
            "test.cart_write_unavailable",
            OWNER_SENTINEL,
        ))
    }

    async fn update_storefront_line_item_pricing(
        &self,
        _: PortContext,
        _: rustok_cart::CartStorefrontLineItemPricingRequest,
    ) -> Result<rustok_cart::CartResponse, PortError> {
        panic!("the context patch must use the aggregate context write")
    }

    async fn remove_storefront_line_item(
        &self,
        _: PortContext,
        _: rustok_cart::CartStorefrontRemoveLineItemRequest,
    ) -> Result<rustok_cart::CartResponse, PortError> {
        panic!("the context patch must not remove a line")
    }

    async fn reprice_storefront_line_items(
        &self,
        _: PortContext,
        _: rustok_cart::CartStorefrontRepriceRequest,
    ) -> Result<rustok_cart::CartResponse, PortError> {
        panic!("the context patch must not write repricing separately")
    }
}

async fn guest_cart_for_port_test(
    db: &DatabaseConnection,
    tenant_id: Uuid,
) -> (rustok_cart::CartResponse, Option<String>) {
    let (metadata, token) = rustok_cart::prepare_guest_cart_metadata(None, json!({}));
    let cart = crate::support::native_cart_shipping_runtime(db.clone())
        .cart_service(db.clone())
        .create_cart(
            tenant_id,
            rustok_cart::CreateCartInput {
                customer_id: None,
                email: None,
                region_id: None,
                country_code: None,
                locale_code: Some("ru-RU".into()),
                selected_shipping_option_id: None,
                currency_code: "EUR".into(),
                metadata,
            },
        )
        .await
        .unwrap();
    (cart, token)
}

#[tokio::test]
async fn rest_cart_context_patch_reads_and_writes_through_the_same_host_cart_port() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let (cart, token) = guest_cart_for_port_test(&db, tenant_id).await;
    let cart_owner =
        crate::support::native_cart_shipping_runtime(db.clone()).cart_service(db.clone());
    let selected = Arc::new(RejectCartContextPatch {
        substitute: std::sync::atomic::AtomicBool::new(false),
        inner: crate::support::native_cart_shipping_runtime(db.clone()).storefront_port(db.clone()),
        calls: Mutex::new(Vec::new()),
    });
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value::<Arc<dyn rustok_cart::CartStorefrontPort>>(selected.clone());
    let app = rustok_commerce::controllers::axum_router(&host)
        .expect("Commerce HTTP should mount with the selected Cart provider")
        .layer(Extension(TenantContextExtension(tenant_context(tenant_id))))
        .layer(Extension(ResolvedRequestLocale {
            requested_locale: Some("ru-RU".into()),
            effective_locale: "ru-RU".into(),
        }));
    let response = rustok_cart::with_guest_cart_request_scope(
        token,
        app.oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{}", cart.id))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"email": "unsaved@example.com"}).to_string(),
                ))
                .unwrap(),
        ),
    )
    .await
    .unwrap();
    let status = response.status();
    let response_body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        String::from_utf8_lossy(&response_body),
    );
    let error: Value = serde_json::from_slice(&response_body).unwrap();
    assert_eq!(error["code"], "test.cart_write_unavailable");
    assert!(!String::from_utf8_lossy(&response_body).contains(OWNER_SENTINEL));
    assert_eq!(
        *selected.calls.lock().unwrap(),
        [
            ("read", cart.id, tenant_id.to_string()),
            ("update", cart.id, tenant_id.to_string()),
        ],
    );
    assert!(
        cart_owner
            .get_cart(tenant_id, cart.id)
            .await
            .unwrap()
            .email
            .is_none()
    );
}

#[tokio::test]
async fn graphql_cart_uses_the_mounted_port_and_never_falls_back_to_a_local_cart() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    enable_module(&db, tenant_id, "cart").await;
    let (cart, token) = guest_cart_for_port_test(&db, tenant_id).await;
    let probe = Arc::new(RejectCartContextPatch {
        substitute: std::sync::atomic::AtomicBool::new(false),
        inner: crate::support::native_cart_shipping_runtime(db.clone()).storefront_port(db.clone()),
        calls: Mutex::new(Vec::new()),
    });
    let ordinary = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(buyer_fixture_policy(&db));
    let mounted = ordinary
        .clone()
        .with_shared_value::<Arc<dyn rustok_cart::CartStorefrontPort>>(probe.clone());
    let runtime_data =
        rustok_commerce::graphql_runtime::attach_schema_data(&GraphqlRuntimeInputs::new(mounted))
            .expect("Commerce GraphQL needs the selected Cart port");
    let schema = || {
        Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(db.clone())
        .data(mock_non_durable_event_bus())
        .data(tenant_context(tenant_id))
        .data(request_context(tenant_id))
    };
    let mounted = schema()
        .data(runtime_data)
        .data(GraphqlRuntimeInputs::new(ordinary))
        .finish();
    let read = format!(r#"{{ storefrontCart(id: "{}") {{id}} }}"#, cart.id);
    let found =
        rustok_cart::with_guest_cart_request_scope(token.clone(), mounted.execute(read.clone()))
            .await;
    assert!(found.errors.is_empty(), "{:?}", found.errors);
    assert_eq!(
        found.data.into_json().unwrap()["storefrontCart"]["id"],
        json!(cart.id)
    );

    let patch = format!(
        r#"mutation {{ updateStorefrontCartContext(cartId: "{}", input: {{email: "unsaved@example.com"}}) {{ cart {{email}} }} }}"#,
        cart.id,
    );
    let refused =
        rustok_cart::with_guest_cart_request_scope(token.clone(), mounted.execute(patch.clone()))
            .await;
    assert_eq!(refused.errors.len(), 1, "{:?}", refused.errors);
    assert!(!refused.errors[0].message.contains(OWNER_SENTINEL));
    assert_eq!(
        refused.errors[0]
            .extensions
            .as_ref()
            .and_then(|ext| ext.get("code")),
        Some(&async_graphql::Value::from("CART_TEMPORARILY_UNAVAILABLE")),
    );
    assert_eq!(
        *probe.calls.lock().unwrap(),
        [
            ("read", cart.id, tenant_id.to_string()),
            ("read", cart.id, tenant_id.to_string()),
            ("update", cart.id, tenant_id.to_string()),
        ],
    );
    let cart_owner =
        crate::support::native_cart_shipping_runtime(db.clone()).cart_service(db.clone());
    assert!(
        cart_owner
            .get_cart(tenant_id, cart.id)
            .await
            .unwrap()
            .email
            .is_none()
    );

    // A substituted response is not displayed or used to authorize a write.
    probe
        .substitute
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let foreign =
        rustok_cart::with_guest_cart_request_scope(token.clone(), mounted.execute(read.clone()))
            .await;
    assert_eq!(foreign.errors.len(), 1);
    assert_eq!(
        foreign.errors[0]
            .extensions
            .as_ref()
            .and_then(|ext| ext.get("code")),
        Some(&async_graphql::Value::from("CART_OPERATION_FAILED"))
    );
    let rejected =
        rustok_cart::with_guest_cart_request_scope(token.clone(), mounted.execute(patch)).await;
    assert_eq!(rejected.errors.len(), 1);
    assert_eq!(
        probe
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| call.0 == "update")
            .count(),
        1
    );

    // Explicit absence dominates a stale bare owner on both raw and mounted paths.
    let withdrawn = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(buyer_fixture_policy(&db))
        .with_shared_value::<Arc<dyn rustok_cart::CartStorefrontPort>>(probe.clone())
        .with_shared_value::<Option<Arc<dyn rustok_cart::CartStorefrontPort>>>(None);
    let before = probe.calls.lock().unwrap().len();
    assert!(matches!(
        rustok_commerce::graphql_runtime::attach_schema_data(&GraphqlRuntimeInputs::new(
            withdrawn.clone()
        )),
        Err(
            rustok_commerce::graphql_runtime::CommerceGraphqlRuntimeError::MissingHostDependency(
                "CartStorefrontPort"
            )
        )
    ));
    assert!(matches!(
        rustok_commerce::controllers::axum_router(&withdrawn),
        Err(
            rustok_commerce::controllers::CommerceControllerError::MissingHostDependency(
                "CartStorefrontPort"
            )
        )
    ));
    let raw = schema().data(GraphqlRuntimeInputs::new(withdrawn)).finish();
    let refused =
        rustok_cart::with_guest_cart_request_scope(token.clone(), raw.execute(read.clone())).await;
    assert_eq!(refused.errors.len(), 1);
    assert_eq!(probe.calls.lock().unwrap().len(), before);

    // Admission is selected but the actual Cart capability is absent.
    let unbound = schema()
        .data(GraphqlRuntimeInputs::new(
            HostRuntimeContext::new(db.clone())
                .with_shared_value(Some(
                    rustok_test_utils::locale_policy::fixture_channel_locale_read_policy(),
                ))
                .with_shared_value(buyer_fixture_policy(&db)),
        ))
        .finish();
    let refused = rustok_cart::with_guest_cart_request_scope(token, unbound.execute(read)).await;
    assert_eq!(refused.errors.len(), 1, "{:?}", refused.errors);
    assert_eq!(
        refused.errors[0]
            .extensions
            .as_ref()
            .and_then(|ext| ext.get("code")),
        Some(&async_graphql::Value::from("CART_TEMPORARILY_UNAVAILABLE")),
    );
}

fn native_checkout_test_pricing(
    db: &sea_orm::DatabaseConnection,
) -> Arc<dyn rustok_pricing::PricingReadPort> {
    let events = mock_non_durable_event_bus();
    rustok_pricing::in_process_pricing_read_port(
        db.clone(),
        events.clone(),
        rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events),
        Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )),
        Some(rustok_region::in_process_region_read_port(db.clone())),
    )
}

struct NativeRegionProbe {
    projection: Option<rustok_region::RegionReadProjection>,
    calls: Mutex<Vec<(String, rustok_region::RegionReadSelector)>>,
}

#[async_trait]
impl rustok_region::RegionReadPort for NativeRegionProbe {
    async fn read_region(
        &self,
        context: PortContext,
        request: rustok_region::RegionReadRequest,
    ) -> Result<Option<rustok_region::RegionReadProjection>, PortError> {
        self.calls
            .lock()
            .unwrap()
            .push((context.tenant_id, request.selector));
        self.projection
            .clone()
            .map(Some)
            .ok_or_else(|| PortError::unavailable("test.region_unavailable", OWNER_SENTINEL))
    }

    async fn list_regions_for_tenant(
        &self,
        _: PortContext,
        _: rustok_region::RegionListRequest,
    ) -> Result<Vec<rustok_region::RegionReadProjection>, PortError> {
        panic!("delivery country must use the country projection, not a region list");
    }
}

async fn seed_native_germany_region(
    db: &DatabaseConnection,
    tenant_id: Uuid,
) -> rustok_region::dto::RegionResponse {
    rustok_region::RegionService::new(db.clone())
        .create_region(
            tenant_id,
            rustok_region::CreateRegionInput {
                translations: vec![rustok_region::RegionTranslationInput {
                    locale: "en".into(),
                    name: "Germany".into(),
                }],
                currency_code: "EUR".into(),
                tax_provider_id: None,
                tax_rate: Decimal::ZERO,
                tax_included: false,
                country_tax_policies: None,
                countries: vec!["DE".into()],
                metadata: json!({}),
            },
        )
        .await
        .expect("the local owner offers the region, so fallback would be observable")
}

#[tokio::test]
async fn native_delivery_country_uses_selected_region_and_never_falls_back() {
    use rustok_api::OptionalAuthContext;
    use rustok_commerce::storefront_checkout_runtime::{
        StorefrontCheckoutRuntime, StorefrontShippingSelectionCommand,
        select_storefront_shipping_option,
    };
    use rustok_region::{RegionReadPort, RegionReadProjection, RegionReadSelector};

    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let tenant = tenant_context(tenant_id);
    let request = request_context(tenant_id);
    let channel_id = Uuid::new_v4();
    let (metadata, token) = rustok_cart::prepare_guest_cart_metadata(None, json!({}));
    let cart = crate::support::native_cart_shipping_runtime(db.clone())
        .cart_service(db.clone())
        .create_cart_with_channel(
            tenant_id,
            rustok_cart::CreateCartInput {
                customer_id: None,
                email: None,
                region_id: None,
                country_code: None,
                locale_code: Some("ru-RU".into()),
                selected_shipping_option_id: None,
                currency_code: "EUR".into(),
                metadata,
            },
            Some(channel_id),
            Some("saved-shop".into()),
        )
        .await
        .unwrap();
    seed_selected_channel_for_locale_test(&db, tenant_id, channel_id).await;
    let region = seed_native_germany_region(&db, tenant_id).await;
    let base = || {
        HostRuntimeContext::new(db.clone())
            .with_shared_value(Some(
                rustok_test_utils::locale_policy::fixture_channel_locale_read_policy(),
            ))
            .with_shared_value(buyer_fixture_policy(&db))
            .with_shared_value(
                rustok_channel::ports::in_process_channel_reference_runtime(db.clone()).2,
            )
            .with_shared_value(crate::support::native_cart_shipping_runtime(db.clone()))
            .with_shared_value(
                crate::support::native_cart_shipping_runtime(db.clone())
                    .storefront_port(db.clone()),
            )
            .with_shared_value(native_checkout_test_pricing(&db))
    };
    let events = mock_non_durable_event_bus();
    let run = |host: HostRuntimeContext, country: Option<&str>| {
        let runtime =
            StorefrontCheckoutRuntime::from_host_shipping_option_reader(&host, events.clone())
                .with_host_cart_storefront_port(&host)
                .with_host_channel_locales(&host)
                .with_host_pricing_read_port(&host)
                .with_host_region_read_port(&host);
        let token = token.clone();
        let tenant = &tenant;
        let request = &request;
        let cart_id = cart.id;
        let delivery_country = country.map(str::to_owned);
        async move {
            rustok_cart::with_guest_cart_request_scope(
                token,
                select_storefront_shipping_option(
                    &runtime,
                    &host,
                    tenant,
                    Some(request),
                    OptionalAuthContext(None),
                    StorefrontShippingSelectionCommand {
                        cart_id,
                        delivery_country,
                        shipping_selections: vec![],
                    },
                ),
            )
            .await
        }
    };
    let carts = crate::support::native_cart_shipping_runtime(db.clone()).cart_service(db.clone());
    let before = serde_json::to_value(carts.get_cart(tenant_id, cart.id).await.unwrap()).unwrap();
    assert!(
        run(base(), Some(" de ")).await.is_err(),
        "missing Region must not fall back",
    );
    let stale = Arc::new(NativeRegionProbe {
        projection: Some(RegionReadProjection {
            region: region.clone(),
        }),
        calls: Mutex::new(Vec::new()),
    });
    let refused = run(
        base()
            .with_shared_value::<Arc<dyn RegionReadPort>>(stale.clone())
            .with_shared_value::<Option<Arc<dyn RegionReadPort>>>(None),
        Some("DE"),
    )
    .await;
    assert!(refused.is_err());
    assert!(
        stale.calls.lock().unwrap().is_empty(),
        "explicit absence must not revive a bare Region"
    );
    let withheld_tenant_region = Arc::new(NativeRegionProbe {
        projection: Some(RegionReadProjection {
            region: region.clone(),
        }),
        calls: Mutex::new(Vec::new()),
    });
    let refused = run(
        base()
            .with_shared_value::<Arc<dyn RegionReadPort>>(withheld_tenant_region.clone())
            .with_shared_value(None::<rustok_channel_ports::SharedChannelLocalePolicyPort>),
        Some("DE"),
    )
    .await;
    assert!(
        refused.is_err(),
        "withdrawn Channel must refuse address edit"
    );
    assert!(withheld_tenant_region.calls.lock().unwrap().is_empty());
    let mut foreign = region.clone();
    foreign.tenant_id = Uuid::new_v4();
    for projection in [None, Some(RegionReadProjection { region: foreign })] {
        let probe = Arc::new(NativeRegionProbe {
            projection,
            calls: Mutex::new(Vec::new()),
        });
        let error = run(
            base().with_shared_value::<Arc<dyn RegionReadPort>>(probe.clone()),
            Some(" de "),
        )
        .await
        .expect_err("unavailable or foreign Region must not change Cart");
        assert!(!error.to_string().contains(OWNER_SENTINEL));
        assert_eq!(
            *probe.calls.lock().unwrap(),
            [(
                tenant_id.to_string(),
                RegionReadSelector::CountryCode("DE".into())
            )],
        );
    }
    assert_eq!(
        serde_json::to_value(carts.get_cart(tenant_id, cart.id).await.unwrap()).unwrap(),
        before,
    );

    let region_id = region.id;
    let selected = Arc::new(NativeRegionProbe {
        projection: Some(RegionReadProjection { region }),
        calls: Mutex::new(Vec::new()),
    });
    run(
        base().with_shared_value::<Arc<dyn RegionReadPort>>(selected.clone()),
        Some(" de "),
    )
    .await
    .expect("valid selected Region can apply the country");
    assert_eq!(selected.calls.lock().unwrap().len(), 1);
    let updated = carts.get_cart(tenant_id, cart.id).await.unwrap();
    assert_eq!(updated.country_code.as_deref(), Some("DE"));
    assert_eq!(updated.region_id, Some(region_id));

    run(base(), None)
        .await
        .expect("a delivery-only update does not need the Region projection");
    let retained = carts.get_cart(tenant_id, cart.id).await.unwrap();
    assert_eq!(retained.country_code.as_deref(), Some("DE"));
    assert_eq!(retained.region_id, Some(region_id));
}

#[tokio::test]
async fn native_checkout_preparation_uses_the_host_cart_for_payment_and_delivery() {
    use rustok_api::OptionalAuthContext;
    use rustok_commerce::storefront_checkout_runtime::{
        StorefrontCheckoutRuntime, StorefrontPaymentCollectionCommand,
        StorefrontShippingSelectionCommand, create_storefront_payment_collection,
        read_storefront_payment_collection, select_storefront_shipping_option,
    };

    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let tenant = tenant_context(tenant_id);
    let request = request_context(tenant_id);
    let (cart, token) = guest_cart_for_port_test(&db, tenant_id).await;
    let probe = Arc::new(RejectCartContextPatch {
        substitute: std::sync::atomic::AtomicBool::new(false),
        inner: crate::support::native_cart_shipping_runtime(db.clone()).storefront_port(db.clone()),
        calls: Mutex::new(Vec::new()),
    });
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(Some(
            rustok_test_utils::locale_policy::fixture_channel_locale_read_policy(),
        ))
        .with_shared_value(buyer_fixture_policy(&db))
        .with_shared_value::<Arc<dyn rustok_cart::CartStorefrontPort>>(probe.clone())
        .with_shared_value(rustok_region::in_process_region_read_port(db.clone()))
        .with_shared_value(rustok_payment_ports::PaymentCartReadRuntime::new(
            rustok_payment::in_process_payment_cart_read_port(db.clone()),
        ))
        .with_shared_value(rustok_payment_ports::PaymentCollectionRuntime::new(
            rustok_payment::in_process_payment_collection_port(db.clone()),
        ));
    let unbound = StorefrontCheckoutRuntime::new(db.clone(), mock_non_durable_event_bus());
    let missing = rustok_cart::with_guest_cart_request_scope(
        token.clone(),
        read_storefront_payment_collection(
            &unbound,
            &tenant,
            &request,
            OptionalAuthContext(None),
            cart.id,
        ),
    )
    .await
    .expect_err("a missing host Cart provider must not read the local database");
    assert_eq!(
        missing.public_code(),
        "STOREFRONT_PAYMENT_COLLECTION_UNAVAILABLE"
    );

    let runtime = unbound
        .with_host_cart_storefront_port(&host)
        .with_host_channel_locales(&host)
        .with_host_payment_ports(&host);
    let read = rustok_cart::with_guest_cart_request_scope(
        token.clone(),
        read_storefront_payment_collection(
            &runtime,
            &tenant,
            &request,
            OptionalAuthContext(None),
            cart.id,
        ),
    )
    .await
    .expect("the selected provider should authorize the guest Cart");
    assert!(read.is_none());

    let missing_pricing = rustok_cart::with_guest_cart_request_scope(
        token.clone(),
        create_storefront_payment_collection(
            &runtime,
            &tenant,
            &request,
            OptionalAuthContext(None),
            StorefrontPaymentCollectionCommand {
                cart_id: cart.id,
                metadata: json!({}),
            },
        ),
    )
    .await
    .expect_err("missing Pricing must stop checkout preparation before the Cart write");
    assert!(missing_pricing.retryable());
    let missing_delivery_pricing = rustok_cart::with_guest_cart_request_scope(
        token.clone(),
        select_storefront_shipping_option(
            &runtime,
            &host,
            &tenant,
            Some(&request),
            OptionalAuthContext(None),
            StorefrontShippingSelectionCommand {
                cart_id: cart.id,
                delivery_country: Some("DE".into()),
                shipping_selections: vec![],
            },
        ),
    )
    .await
    .expect_err("missing Pricing must stop a delivery context write");
    assert!(missing_delivery_pricing.retryable());
    {
        let mut calls = probe.calls.lock().unwrap();
        assert_eq!(
            &calls[1..],
            &[
                ("read", cart.id, tenant_id.to_string()),
                ("read", cart.id, tenant_id.to_string()),
            ],
        );
        calls.truncate(1);
    }

    let host = host.with_shared_value(native_checkout_test_pricing(&db));
    let runtime = runtime.with_host_pricing_read_port(&host);
    let payment = rustok_cart::with_guest_cart_request_scope(
        token.clone(),
        create_storefront_payment_collection(
            &runtime,
            &tenant,
            &request,
            OptionalAuthContext(None),
            StorefrontPaymentCollectionCommand {
                cart_id: cart.id,
                metadata: json!({}),
            },
        ),
    )
    .await
    .expect_err("the selected Cart provider refused repricing before payment creation");
    assert_eq!(
        payment.public_code(),
        "STOREFRONT_PAYMENT_COLLECTION_CREATE_FAILED"
    );

    let shipping = rustok_cart::with_guest_cart_request_scope(
        token,
        select_storefront_shipping_option(
            &runtime,
            &host,
            &tenant,
            Some(&request),
            OptionalAuthContext(None),
            StorefrontShippingSelectionCommand {
                cart_id: cart.id,
                delivery_country: Some("DE".into()),
                shipping_selections: vec![],
            },
        ),
    )
    .await
    .expect_err("the selected Cart provider refused the delivery write");
    assert_eq!(
        shipping.public_code(),
        "STOREFRONT_SHIPPING_SELECTION_FAILED"
    );
    assert_eq!(
        *probe.calls.lock().unwrap(),
        [
            ("read", cart.id, tenant_id.to_string()),
            ("read", cart.id, tenant_id.to_string()),
            ("update", cart.id, tenant_id.to_string()),
            ("read", cart.id, tenant_id.to_string()),
            ("update", cart.id, tenant_id.to_string()),
        ],
    );
    let persisted = crate::support::native_cart_shipping_runtime(db.clone())
        .cart_service(db.clone())
        .get_cart(tenant_id, cart.id)
        .await
        .unwrap();
    assert_eq!(persisted.country_code, cart.country_code);
    assert!(
        rustok_payment::PaymentService::new(db)
            .find_reusable_collection_by_cart(tenant_id, cart.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[derive(Default)]
struct RefusingNativePayment(
    Mutex<
        Vec<(
            PortContext,
            rustok_payment::PaymentCollectionCreateOrReuseRequest,
        )>,
    >,
);

#[async_trait]
impl rustok_payment::PaymentCollectionPort for RefusingNativePayment {
    async fn create_or_reuse_collection(
        &self,
        context: PortContext,
        request: rustok_payment::PaymentCollectionCreateOrReuseRequest,
    ) -> Result<rustok_payment::PaymentCollectionResponse, PortError> {
        self.0.lock().unwrap().push((context, request));
        Err(PortError::unavailable(
            "payment.test_owner_refused",
            OWNER_SENTINEL,
        ))
    }

    async fn read_collection_status(
        &self,
        _: PortContext,
        _: rustok_payment::PaymentCollectionStatusRequest,
    ) -> Result<rustok_payment::PaymentCollectionStatusSnapshot, PortError> {
        panic!("storefront Cart reads must use PaymentCartReadPort")
    }
}

struct ForeignPaymentRead(rustok_payment::PaymentCollectionResponse);

#[async_trait]
impl rustok_payment::PaymentCartReadPort for ForeignPaymentRead {
    async fn find_reusable_collection_by_cart(
        &self,
        _: PortContext,
        _: rustok_payment::ReusablePaymentCollectionByCartRequest,
    ) -> Result<Option<rustok_payment::PaymentCollectionResponse>, PortError> {
        Ok(Some(self.0.clone()))
    }
}

#[tokio::test]
async fn native_payment_preparation_requires_selected_region_only_for_fresh_scoped_metadata() {
    use rustok_api::OptionalAuthContext;
    use rustok_commerce::storefront_checkout_runtime::{
        StorefrontCheckoutRuntime, StorefrontPaymentCollectionCommand,
        create_storefront_payment_collection,
    };
    use rustok_payment::{CreatePaymentCollectionInput, PaymentService};
    use rustok_payment_ports::PaymentCollectionRuntime;
    use rustok_region::{RegionReadPort, RegionReadProjection, RegionReadSelector};

    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let tenant = tenant_context(tenant_id);
    let request = request_context(tenant_id);
    let region = seed_native_germany_region(&db, tenant_id).await;
    let (metadata, token) = rustok_cart::prepare_guest_cart_metadata(None, json!({}));
    let channel_id = Uuid::new_v4();
    let cart = crate::support::native_cart_shipping_runtime(db.clone())
        .cart_service(db.clone())
        .create_cart_with_channel(
            tenant_id,
            rustok_cart::CreateCartInput {
                customer_id: None,
                email: None,
                region_id: Some(region.id),
                country_code: Some("DE".into()),
                locale_code: None,
                selected_shipping_option_id: None,
                currency_code: "EUR".into(),
                metadata,
            },
            Some(channel_id),
            Some("saved-shop".into()),
        )
        .await
        .unwrap();
    let payment = Arc::new(RefusingNativePayment::default());
    let base = HostRuntimeContext::new(db.clone())
        .with_shared_value(Some(
            rustok_test_utils::locale_policy::fixture_channel_locale_read_policy(),
        ))
        .with_shared_value(
            crate::support::native_cart_shipping_runtime(db.clone()).storefront_port(db.clone()),
        )
        .with_shared_value(rustok_payment_ports::PaymentCartReadRuntime::new(
            rustok_payment::in_process_payment_cart_read_port(db.clone()),
        ))
        .with_shared_value(PaymentCollectionRuntime::new(payment.clone()))
        .with_shared_value(native_checkout_test_pricing(&db));
    let run = |host: HostRuntimeContext| {
        let runtime = StorefrontCheckoutRuntime::new(db.clone(), mock_non_durable_event_bus())
            .with_host_cart_storefront_port(&host)
            .with_host_channel_locales(&host)
            .with_host_payment_ports(&host)
            .with_host_pricing_read_port(&host)
            .with_host_region_read_port(&host);
        let token = token.clone();
        let tenant = &tenant;
        let request = &request;
        let cart_id = cart.id;
        async move {
            rustok_cart::with_guest_cart_request_scope(
                token,
                create_storefront_payment_collection(
                    &runtime,
                    tenant,
                    request,
                    OptionalAuthContext(None),
                    StorefrontPaymentCollectionCommand {
                        cart_id,
                        metadata: json!({}),
                    },
                ),
            )
            .await
        }
    };
    let error = run(base.clone())
        .await
        .expect_err("no fallback to the local Region");
    assert_eq!(
        error.public_code(),
        "STOREFRONT_PAYMENT_COLLECTION_CREATE_FAILED"
    );
    assert!(payment.0.lock().unwrap().is_empty());

    let stale = Arc::new(NativeRegionProbe {
        projection: Some(RegionReadProjection {
            region: region.clone(),
        }),
        calls: Mutex::new(Vec::new()),
    });
    let refused = run(base
        .clone()
        .with_shared_value::<Arc<dyn RegionReadPort>>(stale.clone())
        .with_shared_value::<Option<Arc<dyn RegionReadPort>>>(None))
    .await;
    assert!(refused.is_err());
    assert!(stale.calls.lock().unwrap().is_empty());
    assert!(payment.0.lock().unwrap().is_empty());
    let withheld_tenant_region = Arc::new(NativeRegionProbe {
        projection: Some(RegionReadProjection {
            region: region.clone(),
        }),
        calls: Mutex::new(Vec::new()),
    });
    let refused = run(base
        .clone()
        .with_shared_value::<Arc<dyn RegionReadPort>>(withheld_tenant_region.clone())
        .with_shared_value(None::<rustok_channel_ports::SharedChannelLocalePolicyPort>))
    .await;
    assert!(
        refused.is_err(),
        "withdrawn Channel must refuse fresh payment"
    );
    assert!(withheld_tenant_region.calls.lock().unwrap().is_empty());
    assert!(payment.0.lock().unwrap().is_empty());
    let mut foreign = region.clone();
    foreign.tenant_id = Uuid::new_v4();
    for projection in [None, Some(RegionReadProjection { region: foreign })] {
        let probe = Arc::new(NativeRegionProbe {
            projection,
            calls: Mutex::new(Vec::new()),
        });
        let error = run(base
            .clone()
            .with_shared_value::<Arc<dyn RegionReadPort>>(probe.clone()))
        .await
        .expect_err("an unavailable or foreign Region must not invoke Payment creation");
        assert!(!error.to_string().contains(OWNER_SENTINEL));
        assert_eq!(
            *probe.calls.lock().unwrap(),
            [(tenant_id.to_string(), RegionReadSelector::Id(region.id))]
        );
        assert!(payment.0.lock().unwrap().is_empty());
    }

    let selected = Arc::new(NativeRegionProbe {
        projection: Some(RegionReadProjection {
            region: region.clone(),
        }),
        calls: Mutex::new(Vec::new()),
    });
    let error = run(base
        .clone()
        .with_shared_value::<Arc<dyn RegionReadPort>>(selected.clone()))
    .await
    .expect_err("valid Region must reach the selected, refusing Payment provider");
    assert!(!error.to_string().contains(OWNER_SENTINEL));
    assert_eq!(
        *selected.calls.lock().unwrap(),
        [(tenant_id.to_string(), RegionReadSelector::Id(region.id))]
    );
    {
        let calls = payment.0.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].1.metadata["cart_context"]["region_id"],
            json!(region.id)
        );
        assert_eq!(
            calls[0].1.metadata["cart_context"]["currency_code"],
            json!("EUR")
        );
    }

    let existing = PaymentService::new(db.clone())
        .create_collection(
            tenant_id,
            CreatePaymentCollectionInput {
                cart_id: Some(cart.id),
                order_id: None,
                customer_id: None,
                currency_code: "EUR".into(),
                amount: Decimal::ONE,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    let reused =
        run(base.with_shared_value(None::<rustok_channel_ports::SharedChannelLocalePolicyPort>))
            .await
            .expect("reuse must not depend on fresh Channel or Region availability");
    assert_eq!(reused.id, existing.id);
    assert_eq!(payment.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn native_payment_preparation_reads_selected_storage_and_never_falls_back_on_denial() {
    use rustok_api::OptionalAuthContext;
    use rustok_commerce::storefront_checkout_runtime::{
        StorefrontCheckoutRuntime, StorefrontPaymentCollectionCommand,
        create_storefront_payment_collection, read_storefront_payment_collection,
    };
    use rustok_payment::{CreatePaymentCollectionInput, PaymentService};
    use rustok_payment_ports::PaymentCartReadRuntime;
    use rustok_payment_ports::PaymentCollectionRuntime;

    let db = setup_test_db().await;
    let payment_db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    support::ensure_commerce_schema(&payment_db).await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    seed_tenant(&payment_db, tenant_id).await;
    let tenant = tenant_context(tenant_id);
    let request = request_context(tenant_id);
    let (cart, token) = guest_cart_for_port_test(&db, tenant_id).await;
    let refusal = Arc::new(RefusingNativePayment::default());
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(Some(
            rustok_test_utils::locale_policy::fixture_channel_locale_read_policy(),
        ))
        .with_shared_value(
            crate::support::native_cart_shipping_runtime(db.clone()).storefront_port(db.clone()),
        )
        .with_shared_value(rustok_payment_ports::PaymentCartReadRuntime::new(
            rustok_payment::in_process_payment_cart_read_port(payment_db.clone()),
        ))
        .with_shared_value(native_checkout_test_pricing(&db));
    let runtime = StorefrontCheckoutRuntime::new(db.clone(), mock_non_durable_event_bus())
        .with_host_cart_storefront_port(&host)
        .with_host_channel_locales(&host)
        .with_host_payment_ports(&host)
        .with_host_pricing_read_port(&host);
    let command = || StorefrontPaymentCollectionCommand {
        cart_id: cart.id,
        metadata: json!({}),
    };
    let missing = rustok_cart::with_guest_cart_request_scope(
        token.clone(),
        create_storefront_payment_collection(
            &runtime,
            &tenant,
            &request,
            OptionalAuthContext(None),
            command(),
        ),
    )
    .await
    .expect_err("missing command provider must fail closed");
    assert_eq!(
        missing.public_code(),
        "STOREFRONT_PAYMENT_COLLECTION_CREATE_FAILED"
    );

    let host = host.with_shared_value(PaymentCollectionRuntime::new(refusal.clone()));
    let runtime = runtime.with_host_payment_ports(&host);
    let denied = rustok_cart::with_guest_cart_request_scope(
        token.clone(),
        create_storefront_payment_collection(
            &runtime,
            &tenant,
            &request,
            OptionalAuthContext(None),
            command(),
        ),
    )
    .await
    .expect_err("selected Payment refused the command");
    assert!(!denied.to_string().contains(OWNER_SENTINEL));
    {
        let calls = refusal.0.lock().unwrap();
        let [(context, request_sent)] = calls.as_slice() else {
            panic!("expected one Payment command, got {}", calls.len());
        };
        assert_eq!(request_sent.cart_id, Some(cart.id));
        assert_eq!(context.tenant_id, tenant_id.to_string());
        assert_eq!(context.correlation_id, request.correlation_id);
        assert_eq!(context.actor.kind, PortActorKind::Service);
        assert_eq!(
            context.idempotency_key.as_deref(),
            Some(format!("storefront-payment-collection:{}", cart.id).as_str())
        );
    }

    let expected = PaymentService::new(payment_db)
        .create_collection(
            tenant_id,
            CreatePaymentCollectionInput {
                cart_id: Some(cart.id),
                order_id: None,
                customer_id: None,
                currency_code: "EUR".into(),
                amount: Decimal::ONE,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    let selected = rustok_cart::with_guest_cart_request_scope(
        token.clone(),
        read_storefront_payment_collection(
            &runtime,
            &tenant,
            &request,
            OptionalAuthContext(None),
            cart.id,
        ),
    )
    .await
    .unwrap()
    .expect("collection exists only in the selected Payment store");
    assert_eq!(selected.id, expected.id);
    let no_guest_access = read_storefront_payment_collection(
        &runtime,
        &tenant,
        &request,
        OptionalAuthContext(None),
        cart.id,
    )
    .await
    .expect_err("reading from a selected owner still requires guest Cart admission");
    assert_eq!(
        no_guest_access.public_code(),
        "STOREFRONT_PAYMENT_COLLECTION_UNAVAILABLE"
    );

    let reused = rustok_cart::with_guest_cart_request_scope(
        token.clone(),
        create_storefront_payment_collection(
            &runtime,
            &tenant,
            &request,
            OptionalAuthContext(None),
            command(),
        ),
    )
    .await
    .expect("creation reuses the selected owner's existing collection");
    assert_eq!(reused.id, expected.id);
    assert_eq!(refusal.0.lock().unwrap().len(), 1);
    let foreign = rustok_payment::PaymentCollectionResponse {
        tenant_id: Uuid::new_v4(),
        ..expected
    };
    let foreign_host = host.with_shared_value(PaymentCartReadRuntime::new(Arc::new(
        ForeignPaymentRead(foreign),
    )));
    let foreign_runtime = runtime.with_host_payment_ports(&foreign_host);
    let wrong_scope = rustok_cart::with_guest_cart_request_scope(
        token,
        read_storefront_payment_collection(
            &foreign_runtime,
            &tenant,
            &request,
            OptionalAuthContext(None),
            cart.id,
        ),
    )
    .await
    .expect_err("a collection from another tenant must not be returned");
    assert!(!wrong_scope.retryable());
    assert!(
        PaymentService::new(db)
            .find_reusable_collection_by_cart(tenant_id, cart.id)
            .await
            .unwrap()
            .is_none()
    );
}

struct NativeRefundRead {
    tenant_id: Uuid,
    calls: Mutex<Vec<(PortContext, rustok_payment::ListRefundsByOrderRequest)>>,
}

#[async_trait]
impl rustok_payment::PaymentOrderReadPort for NativeRefundRead {
    async fn find_latest_collection_by_order(
        &self,
        _: PortContext,
        _: rustok_payment::LatestPaymentCollectionByOrderRequest,
    ) -> Result<Option<rustok_payment::PaymentCollectionResponse>, PortError> {
        panic!("refund summaries must use the order-scoped refund operation")
    }

    async fn list_refunds_by_order(
        &self,
        context: PortContext,
        request: rustok_payment::ListRefundsByOrderRequest,
    ) -> Result<rustok_payment::PaymentOrderRefundPage, PortError> {
        let order_id = request.order_id;
        self.calls.lock().unwrap().push((context, request));
        let now = chrono::Utc::now();
        Ok(rustok_payment::PaymentOrderRefundPage {
            tenant_id: self.tenant_id,
            order_id,
            items: vec![rustok_payment::RefundResponse {
                id: Uuid::new_v4(),
                tenant_id: self.tenant_id,
                payment_collection_id: Uuid::new_v4(),
                status: "refunded".into(),
                currency_code: "EUR".into(),
                amount: Decimal::ONE,
                reason: None,
                metadata: json!({}),
                created_at: now,
                updated_at: now,
                refunded_at: Some(now),
                cancelled_at: None,
            }],
            total: 1,
        })
    }
}

#[tokio::test]
async fn native_refund_summary_uses_selected_owners_only_after_order_admission() {
    use rustok_api::OptionalAuthContext;
    use rustok_commerce::storefront_checkout_runtime::{
        StorefrontCheckoutRuntime, read_storefront_order_refunds,
    };
    use rustok_customer::{CustomerService, dto::CreateCustomerInput};
    use rustok_payment_ports::PaymentOrderReadRuntime;

    let db = setup_test_db().await;
    let order_db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    support::ensure_commerce_schema(&order_db).await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    seed_tenant(&order_db, tenant_id).await;
    let owner = Uuid::new_v4();
    let stranger = Uuid::new_v4();
    for user_id in [owner, stranger] {
        CustomerService::new(db.clone())
            .create_customer(
                tenant_id,
                CreateCustomerInput {
                    user_id: Some(user_id),
                    email: format!("{user_id}@example.test"),
                    first_name: None,
                    last_name: None,
                    phone: None,
                    locale: None,
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
    }
    let customer = CustomerService::new(db.clone())
        .get_customer_by_user(tenant_id, owner)
        .await
        .unwrap();
    let event_bus = mock_non_durable_event_bus();
    let order = OrderService::new(order_db.clone(), event_bus.clone())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )))
        .create_order(
            tenant_id,
            owner,
            CreateOrderInput {
                customer_id: Some(customer.id),
                currency_code: "EUR".into(),
                shipping_total: Decimal::ZERO,
                line_items: vec![CreateOrderLineItemInput {
                    product_id: None,
                    variant_id: None,
                    fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                    shipping_profile_slug: Some("default".into()),
                    seller_id: None,
                    sku: Some("REFUND-SCOPE".into()),
                    title: "Refund scope".into(),
                    quantity: 1,
                    unit_price: Decimal::ONE,
                    metadata: json!({}),
                }],
                adjustments: vec![],
                tax_lines: vec![],
                metadata: json!({}),
            },
        )
        .await
        .unwrap();

    let probe = Arc::new(NativeRefundRead {
        tenant_id,
        calls: Mutex::new(vec![]),
    });
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(Some(
            rustok_test_utils::locale_policy::fixture_channel_locale_read_policy(),
        ))
        .with_shared_value(CommerceOrderReadRuntime::new(
            rustok_order::in_process_order_read_port(order_db, event_bus.clone()),
        ));
    let customer_db = db.clone();
    let runtime = StorefrontCheckoutRuntime::new(db, event_bus).with_host_order_read_port(&host);
    let tenant = tenant_context(tenant_id);
    let request = request_context(tenant_id);
    let auth = |user_id| OptionalAuthContext(Some(auth_context(tenant_id, user_id)));
    assert!(
        read_storefront_order_refunds(&runtime, &tenant, &request, auth(owner), order.id)
            .await
            .is_err(),
        "without Payment the runtime must not read local storage"
    );

    let host = host.with_shared_value(PaymentOrderReadRuntime::new(probe.clone()));
    let runtime = runtime.with_host_payment_ports(&host);
    let missing_customer =
        read_storefront_order_refunds(&runtime, &tenant, &request, auth(owner), order.id)
            .await
            .expect_err("a local customer record cannot replace an unbound native Customer");
    assert!(missing_customer.retryable());
    assert!(probe.calls.lock().unwrap().is_empty());

    let mismatched = Arc::new(StorefrontCustomerOwner {
        reply: Ok(rustok_customer_ports::CustomerResponse {
            user_id: Some(stranger),
            ..customer.clone()
        }),
        calls: Mutex::default(),
    });
    let invalid_host = host
        .clone()
        .with_shared_value::<Arc<dyn rustok_customer_ports::CustomerReadPort>>(mismatched.clone());
    let denied = read_storefront_order_refunds(
        &runtime.clone().with_host_customer_read_port(&invalid_host),
        &tenant,
        &request,
        auth(owner),
        order.id,
    )
    .await
    .expect_err("another user cannot supply the buyer identity");
    assert!(!denied.retryable());
    assert!(probe.calls.lock().unwrap().is_empty());
    {
        let calls = mismatched.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0.actor.id, owner.to_string());
        assert_eq!(calls[0].0.tenant_id, tenant_id.to_string());
        assert_eq!(calls[0].0.correlation_id, request.correlation_id);
        assert_eq!(calls[0].1, owner);
    }

    let host = host.with_shared_value(rustok_customer::in_process_customer_read_port(customer_db));
    let runtime = runtime.with_host_customer_read_port(&host);
    for caller in [auth(stranger), OptionalAuthContext(None)] {
        assert!(
            read_storefront_order_refunds(&runtime, &tenant, &request, caller, order.id)
                .await
                .is_err()
        );
    }
    let (missing, count) =
        read_storefront_order_refunds(&runtime, &tenant, &request, auth(owner), Uuid::new_v4())
            .await
            .unwrap();
    assert!(missing.is_empty());
    assert_eq!(count, 0);
    assert!(
        probe.calls.lock().unwrap().is_empty(),
        "Payment is not read before Order admission"
    );

    let (refunds, count) =
        read_storefront_order_refunds(&runtime, &tenant, &request, auth(owner), order.id)
            .await
            .unwrap();
    assert_eq!(refunds.len(), 1);
    assert_eq!(count, 1);
    {
        let calls = probe.calls.lock().unwrap();
        let [(context, lookup)] = calls.as_slice() else {
            panic!("expected one Payment lookup");
        };
        assert_eq!(lookup.order_id, order.id);
        assert_eq!(lookup.page, 1);
        assert_eq!(lookup.per_page, 50);
        assert_eq!(context.actor.id, owner.to_string());
        assert_eq!(context.tenant_id, tenant_id.to_string());
        assert_eq!(context.correlation_id, request.correlation_id);
    }
    let foreign_host =
        host.with_shared_value(PaymentOrderReadRuntime::new(Arc::new(NativeRefundRead {
            tenant_id: Uuid::new_v4(),
            calls: Mutex::new(vec![]),
        })));
    let foreign_runtime = runtime.with_host_payment_ports(&foreign_host);
    let foreign =
        read_storefront_order_refunds(&foreign_runtime, &tenant, &request, auth(owner), order.id)
            .await
            .expect_err("a foreign refund must never reach the storefront");
    assert!(!foreign.retryable());
}

#[tokio::test]
async fn manual_fulfillment_uses_selected_order_owner_storage() {
    let commerce_db = setup_test_db().await;
    support::ensure_commerce_schema(&commerce_db).await;
    let order_db = setup_test_db().await;
    support::ensure_commerce_schema(&order_db).await;
    let tenant_id = Uuid::new_v4();
    let operator = Uuid::new_v4();
    seed_tenant(&commerce_db, tenant_id).await;
    let mut auth = auth_context(tenant_id, operator);
    auth.permissions.push(Permission::FULFILLMENTS_CREATE);
    let local_service = OrderService::new(commerce_db.clone(), mock_non_durable_event_bus())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )));
    let (local_order, _) = create_exchange_test_order(&local_service, tenant_id, operator).await;
    // Selected Order storage is separate and does not contain this real local Order.
    let host = host_runtime(
        &commerce_db,
        Arc::new(ScriptedFulfillmentReadPort::recording()),
    )
    .with_shared_value(CommerceOrderReadRuntime::new(
        rustok_order::in_process_order_read_port(order_db, mock_non_durable_event_bus()),
    ));
    let response = rest_router_with_host(&host, tenant_context(tenant_id), auth)
        .oneshot(Request::builder().method("POST").uri("/admin/fulfillments")
            .header("content-type", "application/json")
            .header("X-Tenant-ID", tenant_id.to_string())
            .header("Idempotency-Key", "selected-order-owner-fulfillment")
            .body(Body::from(json!({
                "order_id": local_order.id, "items": [{"order_line_item_id": local_order.line_items[0].id, "quantity": 1, "metadata": {}}],
                "metadata": {}
            }).to_string())).unwrap()).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "{}",
        String::from_utf8_lossy(&body)
    );
    assert!(
        rustok_fulfillment::FulfillmentService::new(commerce_db.clone())
            .list_by_order(tenant_id, local_order.id)
            .await
            .unwrap()
            .is_empty()
    );
}

struct UnavailableProduct;

#[async_trait]
impl rustok_product::ProductCatalogReadPort for UnavailableProduct {
    async fn read_product_projection(
        &self,
        context: PortContext,
        _request: rustok_product::ProductProjectionRequest,
    ) -> Result<rustok_product::dto::ProductResponse, PortError> {
        assert_eq!(context.correlation_id, "test-correlation-id");
        Err(PortError::unavailable("product.offline", OWNER_SENTINEL))
    }

    async fn read_variant_product_projection(
        &self,
        _context: PortContext,
        _request: rustok_product::VariantProductProjectionRequest,
    ) -> Result<rustok_product::dto::ProductResponse, PortError> {
        panic!("brand links use the Product projection")
    }

    async fn list_published_products(
        &self,
        _context: PortContext,
        _request: rustok_product::PublishedProductsRequest,
    ) -> Result<rustok_product::StorefrontProductList, PortError> {
        panic!("brand links use the exact Product projection")
    }
}

#[tokio::test]
async fn product_brand_queries_propagate_the_selected_owner_failure() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    enable_module(&db, tenant_id, "brand").await;
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(Some(
            Arc::new(UnavailableProduct) as Arc<dyn rustok_product_ports::ProductCatalogReadPort>
        ));
    let runtime_data =
        rustok_commerce::graphql_runtime::attach_schema_data(&GraphqlRuntimeInputs::new(host))
            .expect("commerce GraphQL runtime data should compose");
    let schema = Schema::build(
        CommerceQuery,
        CommerceMutation::default(),
        EmptySubscription,
    )
    .data(db)
    .data(tenant_context(tenant_id))
    .data(request_context(tenant_id))
    .data(runtime_data)
    .finish();
    let product_id = Uuid::new_v4();
    for (field, selection) in [("productBrand", "id"), ("productBrands", "brandId")] {
        let response = schema
            .execute(format!(
                r#"{{ {field}(productId: "{product_id}") {{ {selection} }} }}"#,
            ))
            .await;
        assert_eq!(response.errors.len(), 1, "{:?}", response.errors);
        let error = &response.errors[0];
        assert_eq!(error.message, "Product data is temporarily unavailable");
        assert_eq!(
            error.extensions.as_ref().and_then(|ext| ext.get("code")),
            Some(&async_graphql::Value::from(
                "PRODUCT_TEMPORARILY_UNAVAILABLE"
            )),
        );
    }
}

fn rest_router(
    db: &DatabaseConnection,
    tenant: TenantContext,
    auth: AuthContext,
    fulfillment_port: Arc<dyn FulfillmentReadPort>,
) -> Router {
    rest_router_with_host(&host_runtime(db, fulfillment_port), tenant, auth)
}

fn rest_router_with_host(
    host: &HostRuntimeContext,
    tenant: TenantContext,
    auth: AuthContext,
) -> Router {
    rustok_commerce::controllers::axum_router(host)
        .expect("commerce HTTP runtime should compose")
        .layer(Extension(AuthContextExtension(auth)))
        .layer(Extension(TenantContextExtension(tenant)))
        .layer(Extension(ResolvedRequestLocale {
            requested_locale: Some("ru-RU".to_string()),
            effective_locale: "ru-RU".to_string(),
        }))
}

fn response_json(response: &async_graphql::Response) -> Value {
    serde_json::to_value(response).expect("GraphQL response should serialize")
}

fn port_error(kind: PortErrorKind, code: &'static str, retryable: bool) -> PortError {
    PortError::new(kind, code, OWNER_SENTINEL, retryable)
}

fn admin_rest_error_cases() -> [(PortError, StatusCode, &'static str); 7] {
    [
        (
            port_error(PortErrorKind::Validation, "owner.validation", false),
            StatusCode::BAD_REQUEST,
            "commerce_admin_fulfillment_invalid",
        ),
        (
            port_error(PortErrorKind::NotFound, "owner.not_found", false),
            StatusCode::NOT_FOUND,
            "commerce_admin_not_found",
        ),
        (
            port_error(PortErrorKind::Conflict, "owner.conflict", false),
            StatusCode::CONFLICT,
            "commerce_admin_fulfillment_state_conflict",
        ),
        (
            port_error(PortErrorKind::Forbidden, "owner.forbidden", false),
            StatusCode::FORBIDDEN,
            "commerce_permission_denied",
        ),
        (
            port_error(PortErrorKind::Unavailable, "owner.unavailable", true),
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_fulfillment_storage_unavailable",
        ),
        (
            port_error(PortErrorKind::Timeout, "owner.timeout", true),
            StatusCode::SERVICE_UNAVAILABLE,
            "commerce_admin_fulfillment_storage_unavailable",
        ),
        (
            port_error(PortErrorKind::InvariantViolation, "owner.invariant", false),
            StatusCode::INTERNAL_SERVER_ERROR,
            "commerce_admin_fulfillment_failed",
        ),
    ]
}

fn assert_graphql_call_context(call: &RecordedCall, tenant_id: Uuid, resource_id: Uuid) {
    assert_eq!(call.context.tenant_id, tenant_id.to_string());
    assert_eq!(call.context.deadline_ms, Some(2_000));
    assert_eq!(call.context.actor.kind, PortActorKind::Service);
    assert_eq!(
        call.context.actor.id,
        "rustok-commerce.graphql-query-fulfillments"
    );
    assert_eq!(call.context.locale, "en");
    assert_eq!(call.context.channel, None);
    assert_eq!(
        call.context.correlation_id,
        format!(
            "graphql-fulfillment-lifecycle:fulfillment:read_fulfillment_projection:{resource_id}"
        )
    );
}

struct ScriptedShippingOptionReader(std::sync::atomic::AtomicUsize);
impl ScriptedShippingOptionReader {
    fn refuse<T>(&self) -> Result<T, PortError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(PortError::validation("test.shipping_read", OWNER_SENTINEL))
    }
}
#[async_trait]
impl rustok_fulfillment_ports::ShippingOptionReadPort for ScriptedShippingOptionReader {
    async fn list_shipping_option_projections(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::ListShippingOptionProjectionsRequest,
    ) -> Result<Vec<rustok_fulfillment_ports::ShippingOptionResponse>, PortError> {
        self.refuse()
    }
    async fn read_shipping_option_projection(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::ReadShippingOptionProjectionRequest,
    ) -> Result<rustok_fulfillment_ports::ShippingOptionResponse, PortError> {
        self.refuse()
    }
}
#[async_trait]
impl rustok_fulfillment_ports::ShippingOptionAdminReadPort for ScriptedShippingOptionReader {
    async fn list_all_shipping_option_projections(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::ListAllShippingOptionProjectionsRequest,
    ) -> Result<Vec<rustok_fulfillment_ports::ShippingOptionResponse>, PortError> {
        self.refuse()
    }
}
struct ScriptedShippingOptionWriter(std::sync::atomic::AtomicUsize);
#[async_trait]
impl rustok_fulfillment_ports::ShippingOptionAdminCommandPort for ScriptedShippingOptionWriter {
    async fn create_shipping_option(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::CreateAdminShippingOptionRequest,
    ) -> Result<rustok_fulfillment_ports::ShippingOptionResponse, PortError> {
        panic!("unexpected create")
    }
    async fn update_shipping_option(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::UpdateAdminShippingOptionRequest,
    ) -> Result<rustok_fulfillment_ports::ShippingOptionResponse, PortError> {
        panic!("unexpected update")
    }
    async fn deactivate_shipping_option(
        &self,
        context: PortContext,
        _: rustok_fulfillment_ports::DeactivateAdminShippingOptionRequest,
    ) -> Result<rustok_fulfillment_ports::ShippingOptionResponse, PortError> {
        assert!(
            context
                .claims
                .contains(&Permission::FULFILLMENTS_UPDATE.to_string())
        );
        assert!(context.idempotency_key.is_some());
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(PortError::validation("test.shipping_write", OWNER_SENTINEL))
    }
    async fn reactivate_shipping_option(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::ReactivateAdminShippingOptionRequest,
    ) -> Result<rustok_fulfillment_ports::ShippingOptionResponse, PortError> {
        panic!("unexpected reactivate")
    }
}
#[tokio::test]
async fn shipping_option_read_and_write_selection_are_independent_across_transports() {
    use rustok_fulfillment_ports::{ShippingOptionAdminCommandPort, ShippingOptionReadBinding};
    type Write = Arc<dyn ShippingOptionAdminCommandPort>;
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let option_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let read = Arc::new(ScriptedShippingOptionReader(Default::default()));
    let write = Arc::new(ScriptedShippingOptionWriter(Default::default()));
    let base = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(buyer_fixture_policy(&db));
    let mut auth = auth_context(tenant_id, user_id);
    auth.permissions.push(Permission::FULFILLMENTS_UPDATE);
    let query = format!(
        r#"query {{ shippingOption(tenantId: "{tenant_id}", id: "{option_id}") {{ id }} }}"#
    );
    let command = format!(
        r#"mutation {{ deactivateShippingOption(tenantId: "{tenant_id}", id: "{option_id}") {{ id }} }}"#
    );
    let mut expected_read_calls = 0;
    let mut expected_write_calls = 0;
    for (reads_enabled, writes_enabled) in
        [(true, true), (true, false), (false, true), (false, false)]
    {
        let reader = reads_enabled.then(|| ShippingOptionReadBinding {
            storefront: read.clone(),
            admin: read.clone(),
        });
        let writer: Option<Write> = writes_enabled.then(|| write.clone() as Write);
        let host = base
            .clone()
            .with_shared_value(reader)
            .with_shared_value(writer);
        let mounted = graphql_schema_with_host(
            &db,
            tenant_context(tenant_id),
            request_context(tenant_id),
            auth.clone(),
            host.clone(),
        );
        let raw = Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(db.clone())
        .data(mock_non_durable_event_bus())
        .data(tenant_context(tenant_id))
        .data(request_context(tenant_id))
        .data(auth.clone())
        .data(GraphqlRuntimeInputs::new(host.clone()))
        .finish();
        let expected_code = |enabled| {
            if enabled {
                "SHIPPING_OPTION_REQUEST_INVALID"
            } else {
                "SHIPPING_OPTION_TEMPORARILY_UNAVAILABLE"
            }
        };
        for schema in [mounted, raw] {
            for (request, enabled) in [(&query, reads_enabled), (&command, writes_enabled)] {
                let payload =
                    response_json(&schema.execute(GraphqlRequest::new(request.clone())).await);
                assert_eq!(
                    payload["errors"][0]["extensions"]["code"],
                    json!(expected_code(enabled)),
                    "{payload}"
                );
                assert!(!payload.to_string().contains(OWNER_SENTINEL));
            }
        }
        let router = rest_router_with_host(&host, tenant_context(tenant_id), auth.clone());
        for (method, uri, enabled) in [
            (
                "GET",
                format!("/admin/shipping-options/{option_id}"),
                reads_enabled,
            ),
            (
                "POST",
                format!("/admin/shipping-options/{option_id}/deactivate"),
                writes_enabled,
            ),
        ] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header("X-Tenant-ID", tenant_id.to_string())
                        .header("Idempotency-Key", "shipping-option-test")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if enabled {
                    StatusCode::BAD_REQUEST
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                }
            );
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert!(!String::from_utf8_lossy(&body).contains(OWNER_SENTINEL));
        }
        if reads_enabled {
            expected_read_calls += 3;
        }
        if writes_enabled {
            expected_write_calls += 3;
        }
        assert_eq!(
            read.0.load(std::sync::atomic::Ordering::SeqCst),
            expected_read_calls
        );
        assert_eq!(
            write.0.load(std::sync::atomic::Ordering::SeqCst),
            expected_write_calls
        );
    }
}

#[tokio::test]
async fn lifecycle_reader_is_selected_or_withdrawn_across_raw_mounted_and_http() {
    type Read = Arc<dyn rustok_fulfillment_ports::FulfillmentReadPort>;
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let fulfillment_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let probe = Arc::new(ScriptedFulfillmentReadPort::failing(port_error(
        PortErrorKind::Validation,
        "owner.validation",
        false,
    )));
    let explicit: Read = probe.clone();
    let host = host_runtime(&db, probe.clone())
        .with_shared_value(buyer_fixture_policy(&db))
        .with_shared_value(Some(explicit));
    let query = format!(
        r#"query {{ fulfillment(tenantId: "{tenant_id}", id: "{fulfillment_id}") {{ id }} }}"#
    );
    for (selected, expected) in [
        (true, "FULFILLMENT_REQUEST_INVALID"),
        (false, "FULFILLMENT_TEMPORARILY_UNAVAILABLE"),
    ] {
        let host = if selected {
            host.clone()
        } else {
            host.clone().with_shared_value(None::<Read>)
        };
        let mounted = graphql_schema_with_host(
            &db,
            tenant_context(tenant_id),
            request_context(tenant_id),
            auth_context(tenant_id, user_id),
            host.clone(),
        );
        let raw = Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(db.clone())
        .data(mock_non_durable_event_bus())
        .data(tenant_context(tenant_id))
        .data(request_context(tenant_id))
        .data(auth_context(tenant_id, user_id))
        .data(GraphqlRuntimeInputs::new(host.clone()))
        .finish();
        for schema in [mounted, raw] {
            let payload = response_json(&schema.execute(GraphqlRequest::new(query.clone())).await);
            assert_eq!(
                payload["errors"][0]["extensions"]["code"],
                json!(expected),
                "{payload}"
            );
        }
        let response = rest_router_with_host(
            &host,
            tenant_context(tenant_id),
            auth_context(tenant_id, user_id),
        )
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/admin/fulfillments/{fulfillment_id}"))
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(
            response.status(),
            if selected {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            }
        );
        assert_eq!(
            probe.calls().len(),
            3,
            "withdrawal must not poll the stale reader"
        );
    }
}

#[tokio::test]
async fn graphql_fulfillment_lookup_preserves_typed_port_errors_and_redacts_owner_messages() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;

    let cases = [
        (
            port_error(PortErrorKind::Validation, "owner.validation", false),
            "FULFILLMENT_REQUEST_INVALID",
            false,
        ),
        (
            port_error(PortErrorKind::Conflict, "owner.conflict", false),
            "FULFILLMENT_STATE_CONFLICT",
            false,
        ),
        (
            port_error(PortErrorKind::Forbidden, "owner.forbidden", false),
            "FULFILLMENT_ACCESS_DENIED",
            false,
        ),
        (
            port_error(PortErrorKind::Unavailable, "owner.unavailable", true),
            "FULFILLMENT_TEMPORARILY_UNAVAILABLE",
            true,
        ),
        (
            port_error(PortErrorKind::Timeout, "owner.timeout", true),
            "FULFILLMENT_TEMPORARILY_UNAVAILABLE",
            true,
        ),
        (
            port_error(PortErrorKind::InvariantViolation, "owner.invariant", false),
            "FULFILLMENT_OPERATION_FAILED",
            false,
        ),
    ];

    for (error, expected_code, expected_retryable) in cases {
        let fulfillment_id = Uuid::new_v4();
        let port = Arc::new(ScriptedFulfillmentReadPort::failing(error));
        let schema = graphql_schema(
            &db,
            tenant_context(tenant_id),
            request_context(tenant_id),
            auth_context(tenant_id, user_id),
            port.clone(),
        );
        let response = schema
            .execute(GraphqlRequest::new(format!(
                r#"query {{
                    fulfillment(tenantId: "{tenant_id}", id: "{fulfillment_id}") {{ id }}
                }}"#
            )))
            .await;
        let payload = response_json(&response);
        let error = &payload["errors"][0];

        assert_eq!(error["extensions"]["code"], json!(expected_code));
        assert_eq!(error["extensions"]["retryable"], json!(expected_retryable));
        assert!(
            !payload.to_string().contains(OWNER_SENTINEL),
            "owner message escaped through GraphQL: {payload}"
        );

        let calls = port.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].operation, "read_fulfillment_projection");
        assert_graphql_call_context(&calls[0], tenant_id, fulfillment_id);
    }
}

#[tokio::test]
async fn graphql_fulfillment_lookup_keeps_not_found_optional() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let fulfillment_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let port = Arc::new(ScriptedFulfillmentReadPort::failing(port_error(
        PortErrorKind::NotFound,
        "owner.not_found",
        false,
    )));
    let schema = graphql_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id),
        auth_context(tenant_id, user_id),
        port.clone(),
    );

    let response = schema
        .execute(GraphqlRequest::new(format!(
            r#"query {{
                fulfillment(tenantId: "{tenant_id}", id: "{fulfillment_id}") {{ id }}
            }}"#
        )))
        .await;
    let payload = response_json(&response);

    assert!(
        response.errors.is_empty(),
        "optional not-found should not produce GraphQL errors: {:?}",
        response.errors
    );
    assert_eq!(payload["data"]["fulfillment"], Value::Null);
    assert!(!payload.to_string().contains(OWNER_SENTINEL));
    assert_graphql_call_context(&port.calls()[0], tenant_id, fulfillment_id);
}

#[tokio::test]
async fn graphql_list_and_latest_by_order_apply_the_same_deadline_contract() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let order = OrderService::new(db.clone(), mock_non_durable_event_bus())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )))
        .create_order(
            tenant_id,
            user_id,
            CreateOrderInput {
                customer_id: None,
                currency_code: "RUB".to_string(),
                shipping_total: Decimal::ZERO,
                line_items: vec![CreateOrderLineItemInput {
                    product_id: Some(Uuid::new_v4()),
                    variant_id: Some(Uuid::new_v4()),
                    fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                    shipping_profile_slug: Some("default".to_string()),
                    seller_id: None,
                    sku: Some("FULFILLMENT-READ-FAILURE".to_string()),
                    title: "Fulfillment read failure contract".to_string(),
                    quantity: 1,
                    unit_price: Decimal::ONE,
                    metadata: json!({}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: json!({}),
            },
        )
        .await
        .expect("order fixture should be created");

    let port = Arc::new(ScriptedFulfillmentReadPort::recording());
    let schema = graphql_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id),
        auth_context(tenant_id, user_id),
        port.clone(),
    );
    let response = schema
        .execute(GraphqlRequest::new(format!(
            r#"query {{
                fulfillments(
                    tenantId: "{tenant_id}",
                    filter: {{ orderId: "{}", page: 1, perPage: 5 }}
                ) {{
                    total
                }}
                order(tenantId: "{tenant_id}", id: "{}") {{
                    fulfillment {{ id }}
                }}
            }}"#,
            order.id, order.id
        )))
        .await;

    assert!(
        response.errors.is_empty(),
        "list/latest context query failed: {:?}",
        response.errors
    );
    let calls = port.calls();
    let list = calls
        .iter()
        .find(|call| call.operation == "list_fulfillment_projections")
        .expect("list operation should be recorded");
    let latest = calls
        .iter()
        .find(|call| call.operation == "find_latest_fulfillment_by_order_projection")
        .expect("latest-by-order operation should be recorded");

    for call in [list, latest] {
        assert_eq!(call.context.tenant_id, tenant_id.to_string());
        assert_eq!(call.context.deadline_ms, Some(2_000));
        assert_eq!(call.context.actor.kind, PortActorKind::Service);
        assert_eq!(
            call.context.actor.id,
            "rustok-commerce.graphql-query-fulfillments"
        );
        assert_eq!(call.context.locale, "en");
        assert_eq!(call.context.channel, None);
        assert!(call.context.correlation_id.ends_with(&order.id.to_string()));
    }
}

#[tokio::test]
async fn admin_rest_fulfillment_detail_preserves_typed_errors_and_request_context() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;

    for (error, expected_status, expected_code) in admin_rest_error_cases() {
        let fulfillment_id = Uuid::new_v4();
        let port = Arc::new(ScriptedFulfillmentReadPort::failing(error));
        let response = rest_router(
            &db,
            tenant_context(tenant_id),
            auth_context(tenant_id, user_id),
            port.clone(),
        )
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/admin/fulfillments/{fulfillment_id}"))
                .header("X-Tenant-ID", tenant_id.to_string())
                .header("Accept-Language", "ru-RU,ru;q=0.9")
                .body(Body::empty())
                .expect("REST request should build"),
        )
        .await
        .expect("REST request should complete");

        assert_eq!(response.status(), expected_status);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("REST error body should read");
        let payload: Value = serde_json::from_slice(&body).expect("REST error body should be JSON");
        assert_eq!(payload["code"], json!(expected_code));
        assert!(
            !String::from_utf8_lossy(&body).contains(OWNER_SENTINEL),
            "owner message escaped through REST: {}",
            String::from_utf8_lossy(&body)
        );

        let calls = port.calls();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.operation, "read_fulfillment_projection");
        assert_eq!(call.context.tenant_id, tenant_id.to_string());
        assert_eq!(call.context.deadline_ms, Some(2_000));
        assert_eq!(call.context.actor.kind, PortActorKind::User);
        assert_eq!(call.context.actor.id, user_id.to_string());
        assert_eq!(call.context.locale, "ru-RU");
        assert_eq!(call.context.channel, None);
        assert_eq!(
            call.context.correlation_id,
            format!("commerce-admin-fulfillment:show_fulfillment:{fulfillment_id}")
        );
    }
}

#[tokio::test]
async fn admin_rest_fulfillment_list_preserves_typed_errors_and_request_context() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    let customer_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;

    for (error, expected_status, expected_code) in admin_rest_error_cases() {
        let port = Arc::new(ScriptedFulfillmentReadPort::failing(error));
        let response = rest_router(
            &db,
            tenant_context(tenant_id),
            auth_context(tenant_id, user_id),
            port.clone(),
        )
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/admin/fulfillments?status=processing&order_id={order_id}&customer_id={customer_id}&page=1&per_page=5"
                ))
                .header("X-Tenant-ID", tenant_id.to_string())
                .header("Accept-Language", "ru-RU,ru;q=0.9")
                .body(Body::empty())
                .expect("REST list request should build"),
        )
        .await
        .expect("REST list request should complete");

        assert_eq!(response.status(), expected_status);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("REST list error body should read");
        let payload: Value =
            serde_json::from_slice(&body).expect("REST list error body should be JSON");
        assert_eq!(payload["code"], json!(expected_code));
        assert!(
            !String::from_utf8_lossy(&body).contains(OWNER_SENTINEL),
            "owner message escaped through REST list: {}",
            String::from_utf8_lossy(&body)
        );

        let calls = port.calls();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.operation, "list_fulfillment_projections");
        assert_eq!(call.context.tenant_id, tenant_id.to_string());
        assert_eq!(call.context.deadline_ms, Some(2_000));
        assert_eq!(call.context.actor.kind, PortActorKind::User);
        assert_eq!(call.context.actor.id, user_id.to_string());
        assert_eq!(call.context.locale, "ru-RU");
        assert_eq!(call.context.channel, None);
        assert_eq!(
            call.context.correlation_id,
            format!("commerce-admin-fulfillment:list_fulfillments:{tenant_id}")
        );
    }
}

#[derive(Default)]
struct RejectReturnRefund(Mutex<Vec<(PortContext, rustok_payment::CreateAdminRefundRequest)>>);

#[async_trait]
impl rustok_payment::PaymentAdminRefundCommandPort for RejectReturnRefund {
    async fn create_refund(
        &self,
        context: PortContext,
        request: rustok_payment::CreateAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        self.0.lock().unwrap().push((context, request));
        Err(PortError::conflict(
            "payment.refund_reserved_reconciliation_required",
            OWNER_SENTINEL,
        ))
    }

    async fn complete_refund(
        &self,
        _: PortContext,
        _: rustok_payment::CompleteAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        panic!("return decision must not complete the Payment refund directly")
    }

    async fn cancel_refund(
        &self,
        _: PortContext,
        _: rustok_payment::CancelAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        panic!("return decision must not cancel the Payment refund")
    }
}

struct MismatchedCompletionRefund(rustok_payment::RefundResponse);

#[async_trait]
impl rustok_payment::PaymentAdminRefundCommandPort for MismatchedCompletionRefund {
    async fn create_refund(
        &self,
        _: PortContext,
        request: rustok_payment::CreateAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        assert_eq!(request.collection_id, self.0.payment_collection_id);
        assert_ne!(request.input.amount, self.0.amount);
        Ok(self.0.clone())
    }

    async fn complete_refund(
        &self,
        _: PortContext,
        _: rustok_payment::CompleteAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        panic!("a mismatched create result must not reach refund completion")
    }

    async fn cancel_refund(
        &self,
        _: PortContext,
        _: rustok_payment::CancelAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        panic!("a mismatched owner reply must not trigger automatic cancellation")
    }
}

async fn assert_return_completion_rejects_mismatched_refund(
    db: &DatabaseConnection,
    tenant: TenantContext,
    auth: AuthContext,
    return_id: Uuid,
    collection: &rustok_payment::PaymentCollectionResponse,
) {
    use rustok_commerce::entities::return_completion_operation as journal;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    let tenant_id = tenant.id;
    let collection_id = collection.id;
    let now = chrono::Utc::now();
    let refund = rustok_payment::RefundResponse {
        id: Uuid::new_v4(),
        tenant_id,
        payment_collection_id: collection_id,
        status: "pending".into(),
        currency_code: collection.currency_code.clone(),
        amount: collection.amount + Decimal::ONE,
        reason: None,
        metadata: json!({}),
        created_at: now,
        updated_at: now,
        refunded_at: None,
        cancelled_at: None,
    };
    let host = host_runtime(db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
            Arc::new(MismatchedCompletionRefund(refund)),
        ));
    let response = rest_router_with_host(&host, tenant, auth)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/admin/returns/{return_id}/complete"))
                .header("Content-Type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "refund": {
                            "payment_collection_id": collection_id,
                            "amount": collection.amount,
                            "metadata": {},
                            "complete": true
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let operation = journal::Entity::find()
        .filter(journal::Column::TenantId.eq(tenant_id))
        .filter(journal::Column::ReturnId.eq(return_id))
        .one(db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(operation.status, "reconciliation_required");
    assert_eq!(operation.stage, "created");
    assert!(operation.refund_id.is_none());
    assert_eq!(
        OrderService::new(db.clone(), mock_non_durable_event_bus())
            .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy())
            )))
            .get_return(tenant_id, return_id)
            .await
            .unwrap()
            .status,
        "pending"
    );
}

#[tokio::test]
async fn return_refund_uses_selected_shipping_and_payment_owners_and_replays_selected_refund_receipt()
 {
    use rustok_payment::{
        PaymentService,
        dto::{AuthorizePaymentInput, CapturePaymentInput, CreatePaymentCollectionInput},
    };

    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let tenant = tenant_context(tenant_id);
    let mut auth = auth_context(tenant_id, actor);
    auth.permissions
        .extend([Permission::ORDERS_UPDATE, Permission::PAYMENTS_UPDATE]);
    let orders = OrderService::new(db.clone(), mock_non_durable_event_bus()).with_native_runtime(
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    let payments = PaymentService::new(db.clone());

    for use_graphql in [false, true] {
        let order = orders
            .create_order(
                tenant_id,
                actor,
                CreateOrderInput {
                    customer_id: None,
                    currency_code: "usd".into(),
                    shipping_total: Decimal::ZERO,
                    line_items: vec![CreateOrderLineItemInput {
                        product_id: None,
                        variant_id: None,
                        fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                        shipping_profile_slug: Some("default".into()),
                        seller_id: None,
                        sku: None,
                        title: "Return decision item".into(),
                        quantity: 1,
                        unit_price: Decimal::new(1200, 2),
                        metadata: json!({}),
                    }],
                    adjustments: vec![],
                    tax_lines: vec![],
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
        let order_id = order.id;
        let line = order.line_items[0].id;
        let collection = payments
            .create_collection(
                tenant_id,
                CreatePaymentCollectionInput {
                    cart_id: None,
                    order_id: Some(order_id),
                    customer_id: None,
                    currency_code: "usd".into(),
                    amount: order.total_amount,
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
        payments
            .authorize_collection(
                tenant_id,
                collection.id,
                AuthorizePaymentInput {
                    provider_id: Some("manual".into()),
                    provider_payment_id: Some(collection.id.to_string()),
                    amount: None,
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
        payments
            .capture_collection(
                tenant_id,
                collection.id,
                CapturePaymentInput {
                    amount: None,
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
        let collection_id = collection.id;
        let port = Arc::new(if use_graphql {
            ScriptedFulfillmentReadPort {
                list_total: 1,
                ..ScriptedFulfillmentReadPort::recording()
            }
        } else {
            ScriptedFulfillmentReadPort::failing(PortError::unavailable(
                "fulfillment.owner_offline",
                OWNER_SENTINEL,
            ))
        });
        let rest_request = || {
            Request::builder()
                        .method("POST")
                        .uri(format!("/admin/orders/{order_id}/returns/decision"))
                        .header("Content-Type", "application/json")
                        .header("X-Tenant-ID", tenant_id.to_string())
                        .header("Idempotency-Key", "return-selected-shipment-owner")
                        .body(Body::from(json!({
                            "return_request": {"metadata": {}, "items": [{"line_item_id": line, "quantity": 1, "metadata": {}}]},
                            "decision": {
                                "action": "refund",
                                "metadata": {},
                                "refund": {"payment_collection_id": collection_id, "metadata": {}},
                            },
                        }).to_string()))
                        .unwrap()
        };
        if use_graphql {
            let response = graphql_schema(
                &db, tenant.clone(), request_context(tenant_id), auth.clone(), port.clone(),
            )
            .execute(GraphqlRequest::new(format!(
                r#"mutation {{
                    createOrderReturnDecision(
                        tenantId: "{tenant_id}", orderId: "{order_id}",
                        input: {{
                            returnRequest: {{ items: [{{ lineItemId: "{line}", quantity: 1 }}] }},
                            decision: {{ action: "refund", refund: {{ paymentCollectionId: "{collection_id}" }} }}
                        }}
                    ) {{ action }}
                }}"#,
            )))
            .await;
            assert_eq!(response.errors.len(), 1);
            assert!(!response.errors[0].message.contains(OWNER_SENTINEL));
        } else {
            let response = rest_router(&db, tenant.clone(), auth.clone(), port.clone())
                .oneshot(rest_request())
                .await
                .unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert_eq!(
                status,
                StatusCode::SERVICE_UNAVAILABLE,
                "{}",
                String::from_utf8_lossy(&body)
            );
            assert!(!String::from_utf8_lossy(&body).contains(OWNER_SENTINEL));
        }

        let calls = port.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].operation, "list_fulfillment_projections");
        assert_eq!(calls[0].context.tenant_id, tenant_id.to_string());
        assert_eq!(calls[0].context.actor.id, actor.to_string());
        assert!(calls[0].context.idempotency_key.is_none());
        assert!(
            calls[0]
                .context
                .correlation_id
                .ends_with(&format!(":list_return_shipments:{order_id}"))
        );
        let collection = payments
            .get_collection(tenant_id, collection_id)
            .await
            .unwrap();
        assert!(collection.refunds.is_empty());
        let (returns, total) = orders
            .list_returns(
                tenant_id,
                rustok_order::ListOrderReturnsInput {
                    page: 1,
                    per_page: 10,
                    order_id: Some(order_id),
                    status: None,
                },
            )
            .await
            .unwrap();
        // Withheld or contradictory selected shipment evidence now refuses
        // before the first Order effect on both transports.
        assert_eq!(total, 0);
        assert!(returns.is_empty());

        if use_graphql {
            // Seed a separate real pending return for the mismatched completion
            // regression; failed admission must not manufacture that intent.
            let pending = orders
                .create_return(
                    tenant_id,
                    actor,
                    order_id,
                    "fixture-mismatched-completion",
                    rustok_order_ports::CreateOrderReturnInput {
                        reason: None,
                        note: None,
                        items: vec![rustok_order_ports::CreateOrderReturnItemInput {
                            line_item_id: line,
                            quantity: 1,
                            reason: None,
                            note: None,
                            metadata: json!({}),
                        }],
                        metadata: json!({}),
                    },
                )
                .await
                .unwrap();
            assert_return_completion_rejects_mismatched_refund(
                &db,
                tenant.clone(),
                auth.clone(),
                pending.id,
                &collection,
            )
            .await;
        }

        if !use_graphql {
            let selected = Arc::new(RejectReturnRefund::default());
            let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
                .with_shared_value(rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
                    selected.clone(),
                ));
            let response = rest_router_with_host(&host, tenant.clone(), auth.clone())
                .oneshot(rest_request())
                .await
                .unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert_eq!(
                status,
                StatusCode::CONFLICT,
                "{}",
                String::from_utf8_lossy(&body)
            );
            let payload: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                payload["code"],
                "commerce_admin_refund_reconciliation_required"
            );
            assert!(!String::from_utf8_lossy(&body).contains(OWNER_SENTINEL));
            let (returns, total) = orders
                .list_returns(
                    tenant_id,
                    rustok_order_ports::ListOrderReturnsInput {
                        page: 1,
                        per_page: 10,
                        order_id: Some(order_id),
                        status: None,
                    },
                )
                .await
                .unwrap();
            assert_eq!(total, 1);
            let return_id = returns[0].id;
            assert_eq!(returns[0].status, "pending");
            {
                let calls = selected.0.lock().unwrap();
                assert_eq!(calls.len(), 1);
                let (context, request) = &calls[0];
                assert_eq!(context.tenant_id, tenant_id.to_string());
                assert_eq!(context.actor.id, actor.to_string());
                assert_eq!(
                    request.creation_key,
                    format!("order_return:{return_id}:refund")
                );
                assert_eq!(
                    context.idempotency_key.as_deref(),
                    Some(request.creation_key.as_str())
                );
                assert_eq!(request.collection_id, collection_id);
                assert_eq!(request.input.metadata["order_return_id"], json!(return_id));
            }
            assert!(
                payments
                    .get_collection(tenant_id, collection_id)
                    .await
                    .unwrap()
                    .refunds
                    .is_empty()
            );
            assert_eq!(
                orders
                    .get_return(tenant_id, return_id)
                    .await
                    .unwrap()
                    .status,
                "pending"
            );

            // Simulate a committed Payment receipt before the caller can
            // checkpoint the return. Use the exact selected request, not a
            // second legacy refund executor.
            let (saved_context, saved_request) = selected.0.lock().unwrap()[0].clone();
            let committed = rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
                rustok_payment::in_process_payment_admin_refund_command_port(
                    db.clone(),
                    rustok_payment::providers::PaymentProviderRegistry::with_manual_provider(),
                ),
            )
            .command_port()
            .create_refund(saved_context, saved_request)
            .await
            .unwrap();
            let response = rest_router(
                &db,
                tenant.clone(),
                auth.clone(),
                rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
            )
            .oneshot(rest_request())
            .await
            .unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert_eq!(
                status,
                StatusCode::CREATED,
                "{}",
                String::from_utf8_lossy(&body)
            );
            let payload: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(payload["order_return"]["id"], json!(return_id));
            assert_eq!(payload["order_return"]["status"], "completed");
            assert_eq!(payload["refund"]["id"], json!(committed.id));
            let after = payments
                .get_collection(tenant_id, collection_id)
                .await
                .unwrap();
            assert_eq!(after.refunds.len(), 1);
            assert_eq!(after.refunds[0].id, committed.id);
        }
    }
}

struct InterruptFirstExchangeRefund {
    before_commit: bool,
    inner: Arc<dyn rustok_payment::PaymentAdminRefundCommandPort>,
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl rustok_payment::PaymentAdminRefundCommandPort for InterruptFirstExchangeRefund {
    async fn create_refund(
        &self,
        context: PortContext,
        request: rustok_payment::CreateAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        let first = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(request.creation_key.clone());
            calls.len() == 1
        };
        if first && self.before_commit {
            return Err(PortError::unavailable(
                "test.payment_unavailable",
                OWNER_SENTINEL,
            ));
        }
        let refund = self.inner.create_refund(context, request).await?;
        if first {
            return Err(PortError::unavailable("test.reply_lost", OWNER_SENTINEL));
        }
        Ok(refund)
    }

    async fn complete_refund(
        &self,
        _: PortContext,
        _: rustok_payment::CompleteAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        panic!("applying an exchange must not complete a refund")
    }

    async fn cancel_refund(
        &self,
        _: PortContext,
        _: rustok_payment::CancelAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        panic!("applying an exchange must not cancel a refund")
    }
}

async fn capture_exchange_test_payment(
    payments: &rustok_payment::PaymentService,
    tenant_id: Uuid,
    order_id: Uuid,
    amount: Decimal,
) -> Uuid {
    use rustok_payment::dto::{
        AuthorizePaymentInput, CapturePaymentInput, CreatePaymentCollectionInput,
    };

    let collection = payments
        .create_collection(
            tenant_id,
            CreatePaymentCollectionInput {
                cart_id: None,
                order_id: Some(order_id),
                customer_id: None,
                currency_code: "usd".into(),
                amount,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    payments
        .authorize_collection(
            tenant_id,
            collection.id,
            AuthorizePaymentInput {
                provider_id: Some("manual".into()),
                provider_payment_id: Some(collection.id.to_string()),
                amount: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    payments
        .capture_collection(
            tenant_id,
            collection.id,
            CapturePaymentInput {
                amount: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    collection.id
}

async fn create_exchange_test_order(
    orders: &OrderService,
    tenant_id: Uuid,
    actor_id: Uuid,
) -> (
    rustok_order::OrderResponse,
    rustok_order::OrderChangeResponse,
) {
    let order = orders
        .create_order(
            tenant_id,
            actor_id,
            CreateOrderInput {
                customer_id: None,
                currency_code: "usd".into(),
                shipping_total: Decimal::ZERO,
                line_items: vec![CreateOrderLineItemInput {
                    product_id: None,
                    variant_id: None,
                    fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                    shipping_profile_slug: Some("default".into()),
                    seller_id: None,
                    sku: None,
                    title: "Exchange line".into(),
                    quantity: 1,
                    unit_price: Decimal::new(1200, 2),
                    metadata: json!({}),
                }],
                adjustments: vec![],
                tax_lines: vec![],
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    let change = orders
        .create_order_change(
            tenant_id,
            actor_id,
            order.id,
            "create-exchange-for-retry",
            rustok_order::CreateOrderChangeInput {
                change_type: "exchange".into(),
                description: None,
                preview: json!({}),
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    (order, change)
}

#[tokio::test]
async fn graphql_exchange_retry_recovers_lost_refund_reply_without_switching_payment() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let mut auth = auth_context(tenant_id, actor_id);
    auth.permissions
        .extend([Permission::ORDERS_UPDATE, Permission::PAYMENTS_UPDATE]);
    let orders = OrderService::new(db.clone(), mock_non_durable_event_bus()).with_native_runtime(
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    let (order, change) = create_exchange_test_order(&orders, tenant_id, actor_id).await;
    let payments = rustok_payment::PaymentService::new(db.clone());
    let collection =
        capture_exchange_test_payment(&payments, tenant_id, order.id, order.total_amount).await;
    let registry = PaymentProviderRegistry::with_manual_provider();
    let port = Arc::new(InterruptFirstExchangeRefund {
        before_commit: false,
        inner: rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
            rustok_payment::in_process_payment_admin_refund_command_port(
                db.clone(),
                registry.clone(),
            ),
        )
        .command_port(),
        calls: Mutex::new(vec![]),
    });
    let commands = CommercePaymentCommandRuntime::new(
        rustok_payment_ports::PaymentCollectionRuntime::new(
            rustok_payment::in_process_payment_collection_port(db.clone()),
        ),
        rustok_payment_ports::PaymentAdminCollectionCommandRuntime::new(
            rustok_payment::in_process_payment_admin_collection_command_port(
                db.clone(),
                registry,
                rustok_commerce::checkout_execution_admission_port(db.clone()),
            ),
        ),
        rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(port.clone()),
    );
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(commands);
    let schema = graphql_schema_with_host(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id),
        auth,
        host,
    );
    let request = |amount: &str, metadata: &str| {
        let metadata = serde_json::to_string(metadata).unwrap();
        GraphqlRequest::new(format!(
            r#"mutation {{
                applyOrderChange(tenantId: "{tenant_id}", id: "{change_id}", input: {{
                    metadata: {metadata}, differenceRefund: {{ amount: "{amount}" }}
                }}) {{ id status }}
            }}"#,
            change_id = change.id,
        ))
    };
    let first = schema.execute(request("3.50", r#"{"b":2,"a":1}"#)).await;
    assert_eq!(first.errors.len(), 1);
    assert!(!first.errors[0].message.contains(OWNER_SENTINEL));
    assert_eq!(
        orders
            .get_order_change(tenant_id, change.id)
            .await
            .unwrap()
            .status,
        "applied"
    );
    let refunds = payments
        .get_collection(tenant_id, collection)
        .await
        .unwrap()
        .refunds;
    assert_eq!(refunds.len(), 1);
    let saved_refund = refunds[0].id;

    let modified = schema.execute(request("4.00", r#"{"a":1,"b":2}"#)).await;
    assert_eq!(modified.errors.len(), 1);
    assert_eq!(port.calls.lock().unwrap().len(), 1);

    let replay = schema.execute(request("3.5", r#"{"a":1,"b":2}"#)).await;
    assert!(replay.errors.is_empty(), "{:?}", replay.errors);
    assert_eq!(
        replay.data.into_json().unwrap()["applyOrderChange"]["status"],
        "applied"
    );
    let expected_key = format!("order_change:{}:difference_refund", change.id);
    assert_eq!(
        *port.calls.lock().unwrap(),
        vec![expected_key.clone(), expected_key]
    );
    let refunds = payments
        .get_collection(tenant_id, collection)
        .await
        .unwrap()
        .refunds;
    assert_eq!(refunds.len(), 1);
    assert_eq!(refunds[0].id, saved_refund);

    let second =
        capture_exchange_test_payment(&payments, tenant_id, order.id, order.total_amount).await;
    let ambiguous = schema.execute(request("3.50", r#"{"a":1,"b":2}"#)).await;
    assert_eq!(ambiguous.errors.len(), 1);
    assert_eq!(port.calls.lock().unwrap().len(), 2);
    assert!(
        payments
            .get_collection(tenant_id, second)
            .await
            .unwrap()
            .refunds
            .is_empty()
    );
}

#[tokio::test]
async fn rest_exchange_retry_cannot_change_refund_before_payment_reserves_it() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let mut auth = auth_context(tenant_id, actor_id);
    auth.permissions
        .extend([Permission::ORDERS_UPDATE, Permission::PAYMENTS_UPDATE]);
    let orders = OrderService::new(db.clone(), mock_non_durable_event_bus()).with_native_runtime(
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    let (order, change) = create_exchange_test_order(&orders, tenant_id, actor_id).await;
    let payments = rustok_payment::PaymentService::new(db.clone());
    let collection =
        capture_exchange_test_payment(&payments, tenant_id, order.id, order.total_amount).await;
    let port = Arc::new(InterruptFirstExchangeRefund {
        before_commit: true,
        inner: rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
            rustok_payment::in_process_payment_admin_refund_command_port(
                db.clone(),
                PaymentProviderRegistry::with_manual_provider(),
            ),
        )
        .command_port(),
        calls: Mutex::new(vec![]),
    });
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
            port.clone(),
        ));
    let router = rest_router_with_host(&host, tenant_context(tenant_id), auth);
    let request = |amount: &str| {
        Request::builder()
            .method("POST")
            .uri(format!("/admin/order-changes/{}/apply", change.id))
            .header("Content-Type", "application/json")
            .header("X-Tenant-ID", tenant_id.to_string())
            .header("Idempotency-Key", "rest-exchange-refund-terms")
            .body(Body::from(
                json!({
                    "difference_refund": {"amount": amount, "metadata": {}}
                })
                .to_string(),
            ))
            .unwrap()
    };
    let first = router.clone().oneshot(request("3.50")).await.unwrap();
    assert_eq!(first.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        orders
            .get_order_change(tenant_id, change.id)
            .await
            .unwrap()
            .status,
        "applied"
    );
    assert!(
        payments
            .get_collection(tenant_id, collection)
            .await
            .unwrap()
            .refunds
            .is_empty()
    );

    let modified = router.clone().oneshot(request("4.00")).await.unwrap();
    assert_eq!(modified.status(), StatusCode::CONFLICT);
    assert_eq!(port.calls.lock().unwrap().len(), 1);
    assert!(
        payments
            .get_collection(tenant_id, collection)
            .await
            .unwrap()
            .refunds
            .is_empty()
    );

    let replay = router.clone().oneshot(request("3.5")).await.unwrap();
    let status = replay.status();
    let body = to_bytes(replay.into_body(), usize::MAX).await.unwrap();
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let result: Value = serde_json::from_slice(&body).unwrap();
    let refund_id = result["refund"]["id"].clone();
    let replay = router.oneshot(request("3.50")).await.unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    let result: Value =
        serde_json::from_slice(&to_bytes(replay.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(result["refund"]["id"], refund_id);
    let refunds = payments
        .get_collection(tenant_id, collection)
        .await
        .unwrap()
        .refunds;
    assert_eq!(refunds.len(), 1);
    assert_eq!(refunds[0].amount, Decimal::new(350, 2));
}

#[derive(Default)]
struct CancelLifecycleProbe(Mutex<Vec<(PortContext, Uuid)>>);
#[async_trait]
impl rustok_fulfillment_ports::FulfillmentAdminCommandPort for CancelLifecycleProbe {
    async fn ship_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::ShipAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        panic!("unexpected ship")
    }
    async fn deliver_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::DeliverAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        panic!("unexpected deliver")
    }
    async fn reopen_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::ReopenAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        panic!("unexpected reopen")
    }
    async fn reship_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::ReshipAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        panic!("unexpected reship")
    }
    async fn cancel_fulfillment(
        &self,
        context: PortContext,
        request: rustok_fulfillment_ports::CancelAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        self.0
            .lock()
            .unwrap()
            .push((context, request.fulfillment_id));
        Err(PortError::validation(
            "test.fulfillment_cancel",
            OWNER_SENTINEL,
        ))
    }
}

#[tokio::test]
async fn selected_lifecycle_and_label_recovery_withdraw_independently() {
    use rustok_fulfillment_ports::{
        FulfillmentAdminCommandPort, FulfillmentAdminCommandRuntime,
        FulfillmentAdminCreateCommandPort, FulfillmentAdminCreateCommandRuntime,
    };
    type Lifecycle = Arc<dyn FulfillmentAdminCommandPort>;
    type Create = Arc<dyn FulfillmentAdminCreateCommandPort>;
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let fulfillment_id = Uuid::new_v4();
    let operation_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let mut auth = auth_context(tenant_id, actor);
    auth.permissions.extend([
        Permission::FULFILLMENTS_UPDATE,
        Permission::FULFILLMENTS_MANAGE,
    ]);
    let lifecycle = Arc::new(CancelLifecycleProbe::default());
    let create = Arc::new(RefuseLabelRecovery::default());
    let base = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(buyer_fixture_policy(&db))
        .with_shared_value(FulfillmentAdminCommandRuntime::new(lifecycle.clone()))
        .with_shared_value(FulfillmentAdminCreateCommandRuntime::new(create.clone()));
    let query = format!(
        r#"mutation {{ cancelFulfillment(tenantId: "{tenant_id}", id: "{fulfillment_id}", input: {{reason: "cancel"}}, idempotencyKey: "stable-cancel") {{ id }} }}"#
    );
    let mut expected_lifecycle_calls = 0;
    let mut expected_create_calls = 0;
    for (lifecycle_enabled, create_enabled) in
        [(true, true), (true, false), (false, true), (false, false)]
    {
        let selected_lifecycle: Option<Lifecycle> =
            lifecycle_enabled.then(|| lifecycle.clone() as Lifecycle);
        let selected_create: Option<Create> = create_enabled.then(|| create.clone() as Create);
        let host = base
            .clone()
            .with_shared_value(selected_lifecycle)
            .with_shared_value(selected_create);
        let mounted = graphql_schema_with_host(
            &db,
            tenant_context(tenant_id),
            request_context(tenant_id),
            auth.clone(),
            host.clone(),
        );
        let raw = Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(db.clone())
        .data(mock_non_durable_event_bus())
        .data(tenant_context(tenant_id))
        .data(request_context(tenant_id))
        .data(auth.clone())
        .data(GraphqlRuntimeInputs::new(host.clone()))
        .finish();
        for schema in [mounted, raw] {
            let payload = response_json(&schema.execute(GraphqlRequest::new(query.clone())).await);
            assert_eq!(
                payload["errors"][0]["extensions"]["code"],
                json!(if lifecycle_enabled {
                    "FULFILLMENT_REQUEST_INVALID"
                } else {
                    "FULFILLMENT_TEMPORARILY_UNAVAILABLE"
                }),
                "{payload}"
            );
            assert!(!payload.to_string().contains(OWNER_SENTINEL));
        }
        let router = rest_router_with_host(&host, tenant_context(tenant_id), auth.clone());
        let result = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/admin/fulfillments/{fulfillment_id}/cancel"))
                    .header("X-Tenant-ID", tenant_id.to_string())
                    .header("Idempotency-Key", "stable-cancel")
                    .header("Content-Type", "application/json")
                    .body(Body::from(r#"{"reason":"cancel","metadata":{}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            result.status(),
            if lifecycle_enabled {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            }
        );
        assert!(
            !String::from_utf8_lossy(&to_bytes(result.into_body(), usize::MAX).await.unwrap())
                .contains(OWNER_SENTINEL)
        );
        let result = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/admin/fulfillment-provider-operations/{operation_id}/retry-create-label"
                    ))
                    .header("X-Tenant-ID", tenant_id.to_string())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(result.status(), StatusCode::SERVICE_UNAVAILABLE);
        if lifecycle_enabled {
            expected_lifecycle_calls += 3;
        }
        if create_enabled {
            expected_create_calls += 1;
        }
        let calls = lifecycle.0.lock().unwrap();
        assert_eq!(calls.len(), expected_lifecycle_calls);
        assert!(calls.iter().all(|(context, id)| *id == fulfillment_id
            && context.idempotency_key.as_deref() == Some("stable-cancel")));
        assert_eq!(create.0.lock().unwrap().len(), expected_create_calls);
    }
}

#[derive(Default)]
struct RefuseLabelRecovery(Mutex<Vec<(PortContext, Uuid)>>);

#[async_trait]
impl rustok_fulfillment::FulfillmentAdminCreateCommandPort for RefuseLabelRecovery {
    async fn create_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::CreateAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        panic!("label recovery must not create a fulfillment")
    }

    async fn retry_create_label(
        &self,
        context: PortContext,
        request: rustok_fulfillment::RetryCreateLabelRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        self.0.lock().unwrap().push((context, request.operation_id));
        Err(PortError::unavailable(
            "fulfillment.owner_offline",
            OWNER_SENTINEL,
        ))
    }
}

#[tokio::test]
async fn rest_label_retry_keeps_selected_owner_and_operator_context() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let operator = Uuid::new_v4();
    let operation_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let mut auth = auth_context(tenant_id, operator);
    auth.permissions.push(Permission::FULFILLMENTS_MANAGE);
    let owner = Arc::new(RefuseLabelRecovery::default());
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(
            rustok_fulfillment::FulfillmentAdminCreateCommandRuntime::new(owner.clone()),
        );
    let response = rest_router_with_host(&host, tenant_context(tenant_id), auth)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/admin/fulfillment-provider-operations/{operation_id}/retry-create-label"
                ))
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(!String::from_utf8_lossy(&body).contains(OWNER_SENTINEL));
    let calls = owner.0.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let (context, received_operation) = &calls[0];
    assert_eq!(*received_operation, operation_id);
    assert_eq!(context.tenant_id, tenant_id.to_string());
    assert_eq!(context.actor.id, operator.to_string());
    assert_eq!(context.deadline_ms, Some(30_000));
    assert!(context.idempotency_key.is_none());
}

#[derive(Default)]
struct RefuseOrderShipment(Mutex<Vec<(PortContext, rustok_order::ShipOrderRequest)>>);

#[async_trait]
impl rustok_order::OrderAdminCommandPort for RefuseOrderShipment {
    async fn mark_paid(
        &self,
        _: PortContext,
        _: rustok_order::MarkOrderPaidRequest,
    ) -> Result<rustok_order::OrderResponse, PortError> {
        panic!("shipment projection must not mark the order paid")
    }

    async fn ship(
        &self,
        context: PortContext,
        request: rustok_order::ShipOrderRequest,
    ) -> Result<rustok_order::OrderResponse, PortError> {
        self.0.lock().unwrap().push((context, request));
        Err(PortError::unavailable(
            "order.owner_offline",
            OWNER_SENTINEL,
        ))
    }

    async fn deliver(
        &self,
        _: PortContext,
        _: rustok_order::DeliverOrderRequest,
    ) -> Result<rustok_order::OrderResponse, PortError> {
        panic!("shipment projection must not deliver after a refused shipment")
    }

    async fn cancel(
        &self,
        _: PortContext,
        _: rustok_order::CancelOrderRequest,
    ) -> Result<rustok_order::OrderResponse, PortError> {
        panic!("shipment projection must not cancel the order")
    }
}

#[tokio::test]
async fn shipment_status_uses_selected_fulfillment_truth_and_refuses_incomplete_history() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let mut auth = auth_context(tenant_id, actor);
    auth.permissions.push(Permission::ORDERS_UPDATE);
    let events = mock_non_durable_event_bus();
    let orders = OrderService::new(db.clone(), events.clone()).with_native_runtime(Some(
        rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        ),
    ));
    let (order, _) = create_exchange_test_order(&orders, tenant_id, actor).await;
    let order_id = order.id;
    orders
        .confirm_order(tenant_id, actor, order_id)
        .await
        .unwrap();
    orders
        .mark_paid(
            tenant_id,
            actor,
            order_id,
            "test-payment".into(),
            "manual".into(),
        )
        .await
        .unwrap();

    let unavailable = Arc::new(ScriptedFulfillmentReadPort::failing(
        PortError::unavailable("fulfillment.owner_unavailable", OWNER_SENTINEL),
    ));
    let response = rest_router(
        &db,
        tenant_context(tenant_id),
        auth.clone(),
        unavailable.clone(),
    )
    .oneshot(
        Request::builder()
            .method("POST")
            .uri(format!("/admin/orders/{order_id}/ship"))
            .header("Content-Type", "application/json")
            .header("X-Tenant-ID", tenant_id.to_string())
            .header("Idempotency-Key", "selected-shipment-truth")
            .body(Body::from(
                json!({"tracking_number": "manual-track", "carrier": "manual"}).to_string(),
            ))
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let calls = unavailable.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].context.actor.id, actor.to_string());
    assert!(calls[0].context.idempotency_key.is_none());

    let partial = Arc::new(ScriptedFulfillmentReadPort {
        list_total: 1,
        ..ScriptedFulfillmentReadPort::recording()
    });
    let response = graphql_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id),
        auth,
        partial.clone(),
    )
    .execute(GraphqlRequest::new(format!(
        r#"mutation {{
            shipOrder(
                tenantId: "{tenant_id}", userId: "{actor}", id: "{order_id}",
                input: {{ trackingNumber: "manual-track", carrier: "manual" }}
            ) {{ status }}
        }}"#,
    )))
    .await;
    assert_eq!(response.errors.len(), 1);
    assert_eq!(partial.calls().len(), 1);
    assert_eq!(
        orders.get_order(tenant_id, order_id).await.unwrap().status,
        "paid"
    );

    let now = chrono::Utc::now();
    let fulfillment_id = Uuid::new_v4();
    let selected = Arc::new(ScriptedFulfillmentReadPort {
        list_total: 1,
        list_items: vec![FulfillmentResponse {
            id: fulfillment_id,
            tenant_id,
            order_id,
            shipping_option_id: None,
            customer_id: None,
            status: "shipped".into(),
            carrier: Some("selected-carrier".into()),
            tracking_number: Some("selected-track".into()),
            delivered_note: None,
            cancellation_reason: None,
            items: vec![rustok_fulfillment::FulfillmentItemResponse {
                id: Uuid::new_v4(),
                fulfillment_id,
                order_line_item_id: order.line_items[0].id,
                quantity: 1,
                shipped_quantity: 1,
                delivered_quantity: 0,
                metadata: json!({}),
                created_at: now,
                updated_at: now,
            }],
            metadata: json!({}),
            created_at: now,
            updated_at: now,
            shipped_at: Some(now),
            delivered_at: None,
            cancelled_at: None,
        }],
        ..ScriptedFulfillmentReadPort::recording()
    });
    let order_reads = rustok_order::in_process_order_read_port(db.clone(), events.clone());
    let refusing = Arc::new(RefuseOrderShipment::default());
    let error = rustok_commerce::OrderShipmentProjector::new(
        order_reads.clone(),
        refusing.clone(),
        selected.clone(),
    )
    .project(tenant_id, actor, order_id)
    .await
    .unwrap_err();
    assert_eq!(error.code, "order.owner_offline");
    assert_eq!(
        orders.get_order(tenant_id, order_id).await.unwrap().status,
        "paid"
    );
    {
        let calls = refusing.0.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0.actor.id, actor.to_string());
        assert_eq!(
            calls[0].0.idempotency_key.as_deref(),
            Some(format!("commerce-order-shipment:{order_id}:ship").as_str()),
        );
        assert_eq!(calls[0].1.order_id, order_id);
        assert_eq!(calls[0].1.tracking_number, "selected-track");
    }
    let truth = rustok_commerce::OrderShipmentProjector::new(
        order_reads,
        rustok_order::in_process_order_admin_command_port_with_runtime(
            db,
            events,
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        ),
        selected.clone(),
    )
    .project(tenant_id, actor, order_id)
    .await
    .unwrap();
    assert_eq!(truth, rustok_commerce::ShipmentTruth::Shipped);
    assert_eq!(
        orders.get_order(tenant_id, order_id).await.unwrap().status,
        "shipped"
    );
    assert_eq!(selected.calls().len(), 2);
}

#[derive(Default)]
struct StorefrontListProbe(
    Mutex<
        Vec<(
            PortContext,
            rustok_product::FilteredPublishedProductsRequest,
        )>,
    >,
);

#[async_trait]
impl rustok_product::ProductStorefrontCatalogListPort for StorefrontListProbe {
    async fn list_filtered_published_products(
        &self,
        context: PortContext,
        request: rustok_product::FilteredPublishedProductsRequest,
    ) -> Result<rustok_product::StorefrontProductList, PortError> {
        let stall = request.query.search.as_deref() == Some("stall");
        let page = rustok_product::StorefrontProductList {
            applied_brand_id: request.brand_id,
            applied_tag_id: request.query.tag_id,
            applied_price_filter: None,
            price_filter_available: None,
            items: vec![],
            total: 0,
            page: request.query.page,
            per_page: request.query.per_page,
            has_next: false,
        };
        let unavailable = {
            let mut calls = self.0.lock().unwrap();
            let unavailable = !calls.is_empty();
            calls.push((context, request));
            unavailable
        };
        if stall {
            return std::future::pending().await;
        }
        if unavailable {
            Err(PortError::unavailable(
                "product.offline",
                "private owner detail",
            ))
        } else {
            Ok(page)
        }
    }
}

#[tokio::test]
async fn storefront_filtered_list_uses_one_host_binding_and_fails_closed_without_it() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    enable_module(&db, tenant_id, "product").await;
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()));
    let probe = Arc::new(StorefrontListProbe::default());
    let bound =
        host.clone()
            .with_shared_value(rustok_product::ProductStorefrontCatalogListRuntime::new(
                probe.clone(),
            ));
    let schema = |host| {
        let runtime =
            rustok_commerce::graphql_runtime::attach_schema_data(&GraphqlRuntimeInputs::new(host))
                .unwrap();
        Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(db.clone())
        .data(tenant_context(tenant_id))
        .data(runtime)
        .finish()
    };
    let query = r#"{ storefrontProductCatalog(locale: "fi", filter: { page: 835, perPage: 12, search: "50%" }) { total page perPage } }"#;
    const TRACE_PARENT: &str = "00-463ac35c9f6413ad48485a3953bb6124-0020000000000001-01";
    let with_traceparent = |query: &str, traceparent: &str| {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("traceparent", traceparent.parse().unwrap());
        async_graphql::Request::new(query).data(headers)
    };
    let mounted = schema(bound);
    // The server normally attaches the site's admitted locale policy to each request.
    let allows_finnish = rustok_api::SiteLocaleAdmission::new(["ru-RU", "fi"], "ru-RU".into());
    let first = mounted
        .execute(with_traceparent(query, TRACE_PARENT).data(allows_finnish))
        .await;
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    assert_eq!(
        first.data.into_json().unwrap(),
        json!({
            "storefrontProductCatalog": {"total": 0, "page": 835, "perPage": 12}
        })
    );
    // Without policy data, the explicit preference cannot override the negotiated locale.
    let owner_error = mounted
        .execute(with_traceparent(query, "malformed").data(RequestContext {
            locale: "sv".into(),
            ..request_context(tenant_id)
        }))
        .await;
    let absent_binding = schema(host).execute(query).await;
    let russian_only = rustok_api::SiteLocaleAdmission::new(["ru-RU"], "ru-RU".into());
    let stalled_owner = mounted
        .execute(GraphqlRequest::new(query.replace("50%", "stall")).data(russian_only))
        .await;
    for response in [owner_error, absent_binding, stalled_owner] {
        assert_eq!(response.errors.len(), 1, "{:?}", response.errors);
        assert_eq!(
            response.errors[0].message,
            "Product data is temporarily unavailable"
        );
    }
    let calls = probe.0.lock().unwrap();
    assert_eq!(calls.len(), 3);
    for (index, (context, request)) in calls.iter().enumerate() {
        assert_eq!(context.tenant_id, tenant_id.to_string());
        assert_eq!(
            context.traceparent.as_deref(),
            (index == 0).then_some(TRACE_PARENT)
        );
        // The resolver already spent part of the deadline on admission.
        assert!(context.deadline_ms.is_some_and(|ms| ms > 0 && ms < 2_000));
        let expected_locale = ["fi", "sv", "ru-RU"][index];
        assert_eq!(context.locale, expected_locale);
        assert_eq!(request.locale.as_deref(), Some(expected_locale));
        assert_eq!(request.fallback_locale.as_deref(), Some("ru-RU"));
        assert_eq!(request.query.page, 835);
        assert_eq!(
            request.query.search.as_deref(),
            Some(if index == 2 { "stall" } else { "50%" })
        );
    }
}

#[derive(Default)]
struct RefundRetryOwnerProbe(Mutex<Vec<(PortContext, Uuid)>>);

#[async_trait]
impl rustok_payment::PaymentAdminRefundCommandPort for RefundRetryOwnerProbe {
    async fn create_refund(
        &self,
        _: PortContext,
        _: rustok_payment::CreateAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        panic!("retry must not create a refund")
    }

    async fn complete_refund(
        &self,
        _: PortContext,
        _: rustok_payment::CompleteAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        panic!("retry must not complete a refund")
    }

    async fn cancel_refund(
        &self,
        _: PortContext,
        _: rustok_payment::CancelAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        panic!("retry must not cancel a refund")
    }

    async fn retry_refund_provider(
        &self,
        context: PortContext,
        input: rustok_payment::RetryRefundProviderRequest,
    ) -> Result<rustok_payment::RefundResponse, PortError> {
        self.0.lock().unwrap().push((context, input.refund_id));
        Err(PortError::unavailable("payment.offline", OWNER_SENTINEL))
    }
}

#[tokio::test]
async fn retry_refund_provider_uses_selected_payment_and_only_resumes_safe_journal_states() {
    use rustok_payment::{
        BeginProviderOperation, PROVIDER_OPERATION_COMMITTED, PROVIDER_OPERATION_ERROR,
        PROVIDER_OPERATION_RECONCILIATION_REQUIRED, PaymentProviderOperationJournal,
        PaymentRefundCreationService, PaymentService,
        dto::{
            AuthorizePaymentInput, CapturePaymentInput, CreatePaymentCollectionInput,
            CreateRefundInput,
        },
        providers::PaymentProviderOperationRequest,
    };
    use rustok_payment_ports::PaymentAdminRefundCommandRuntime;

    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    enable_module(&db, tenant_id, "commerce").await;
    let payment = PaymentService::new(db.clone());
    let collection = payment
        .create_collection(
            tenant_id,
            CreatePaymentCollectionInput {
                cart_id: Some(Uuid::new_v4()),
                order_id: None,
                customer_id: None,
                currency_code: "usd".into(),
                amount: Decimal::new(30, 0),
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    payment
        .authorize_collection(
            tenant_id,
            collection.id,
            AuthorizePaymentInput {
                provider_id: Some("manual".into()),
                provider_payment_id: None,
                amount: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    payment
        .capture_collection(
            tenant_id,
            collection.id,
            CapturePaymentInput {
                amount: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();

    let refunds = PaymentRefundCreationService::new(db.clone());
    let journal = PaymentProviderOperationJournal::new(db.clone());
    let seed = |name: &'static str| {
        let refunds = &refunds;
        let journal = &journal;
        async move {
            let refund = refunds
                .create_or_replay(
                    tenant_id,
                    collection.id,
                    name,
                    CreateRefundInput {
                        amount: Decimal::new(5, 0),
                        reason: None,
                        metadata: json!({}),
                    },
                )
                .await
                .unwrap();
            let key = format!("payment_refund:{}", refund.id);
            let row = journal
                .begin(BeginProviderOperation {
                    tenant_id,
                    payment_collection_id: collection.id,
                    refund_id: Some(refund.id),
                    operation: "refund".into(),
                    provider_id: "manual".into(),
                    idempotency_key: key.clone(),
                    request_payload: serde_json::to_value(PaymentProviderOperationRequest {
                        tenant_id,
                        collection_id: collection.id,
                        amount: refund.amount,
                        currency_code: refund.currency_code,
                        idempotency_key: Some(key),
                        metadata: json!({"original": name}),
                    })
                    .unwrap(),
                })
                .await
                .unwrap();
            assert!(
                journal
                    .claim_execution(tenant_id, row.id)
                    .await
                    .unwrap()
                    .is_some()
            );
            (refund.id, row)
        }
    };
    let (retry_id, retry) = seed("provider-error").await;
    journal
        .mark_provider_error(tenant_id, retry.id, "safe fixture error")
        .await
        .unwrap();
    let (unknown_id, unknown) = seed("provider-unknown").await;
    journal
        .mark_reconciliation_required(tenant_id, unknown.id, "unknown fixture")
        .await
        .unwrap();
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()));
    let probe = Arc::new(RefundRetryOwnerProbe::default());
    let alternative = host
        .clone()
        .with_shared_value(CommercePaymentCommandRuntime::new(
            rustok_payment_ports::PaymentCollectionRuntime::new(
                rustok_payment::in_process_payment_collection_port(db.clone()),
            ),
            rustok_payment_ports::PaymentAdminCollectionCommandRuntime::new(
                rustok_payment::in_process_payment_admin_collection_command_port(
                    db.clone(),
                    PaymentProviderRegistry::with_manual_provider(),
                    rustok_commerce::checkout_execution_admission_port(db.clone()),
                ),
            ),
            PaymentAdminRefundCommandRuntime::new(probe.clone()),
        ));
    let schema = |host, allowed| {
        let runtime =
            rustok_commerce::graphql_runtime::attach_schema_data(&GraphqlRuntimeInputs::new(host))
                .unwrap();
        let mut auth = auth_context(tenant_id, user_id);
        if allowed {
            auth.permissions.push(Permission::PAYMENTS_UPDATE);
        }
        Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(db.clone())
        .data(tenant_context(tenant_id))
        .data(request_context(tenant_id))
        .data(auth)
        .data(runtime)
        .finish()
    };
    let query = |tenant, refund| {
        format!(
            r#"mutation {{ retryRefundProvider(tenantId: "{tenant}", refundId: "{refund}") {{ id status }} }}"#
        )
    };
    let retry_query = query(tenant_id, retry_id);
    let denied = schema(alternative.clone(), false)
        .execute(retry_query.as_str())
        .await;
    assert!(!denied.errors.is_empty(), "{denied:?}");
    let selected = schema(alternative, true);
    assert!(
        !selected
            .execute(query(Uuid::new_v4(), retry_id))
            .await
            .errors
            .is_empty()
    );
    let response = response_json(&selected.execute(retry_query.as_str()).await);
    assert_eq!(
        response["errors"][0]["extensions"]["code"],
        "PAYMENT_RECONCILIATION_TEMPORARILY_UNAVAILABLE"
    );
    assert!(!response.to_string().contains(OWNER_SENTINEL));
    {
        let calls = probe.0.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, retry_id);
        assert_eq!(calls[0].0.tenant_id, tenant_id.to_string());
        assert_eq!(calls[0].0.actor.id, user_id.to_string());
    }
    assert_eq!(
        journal.get(tenant_id, retry.id).await.unwrap().status,
        PROVIDER_OPERATION_ERROR
    );

    let embedded = schema(host, true);
    let response = response_json(&embedded.execute(query(tenant_id, unknown_id)).await);
    assert_eq!(
        response["errors"][0]["extensions"]["code"],
        "PAYMENT_RECONCILIATION_REQUIRED"
    );
    assert_eq!(
        journal.get(tenant_id, unknown.id).await.unwrap().status,
        PROVIDER_OPERATION_RECONCILIATION_REQUIRED
    );
    let first = embedded.execute(retry_query.as_str()).await;
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    assert_eq!(
        response_json(&first)["data"]["retryRefundProvider"]["id"],
        retry_id.to_string()
    );
    let committed = journal.get(tenant_id, retry.id).await.unwrap();
    assert_eq!(committed.status, PROVIDER_OPERATION_COMMITTED);
    assert_eq!(committed.request_payload, retry.request_payload);
    let replay = embedded.execute(retry_query.as_str()).await;
    assert!(replay.errors.is_empty(), "{:?}", replay.errors);
    assert_eq!(journal.get(tenant_id, retry.id).await.unwrap(), committed);
}

#[tokio::test]
async fn reconciliation_queue_uses_selected_fulfillment_and_rejects_unscoped_results() {
    use rustok_fulfillment::{
        BeginProviderOperation, CreateFulfillmentInput, FulfillmentProviderOperationJournal,
        FulfillmentReconciliationOperation, FulfillmentService, in_process_fulfillment_read_port,
    };

    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let orders = OrderService::new(db.clone(), mock_non_durable_event_bus()).with_native_runtime(
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    let (order, _) = create_exchange_test_order(&orders, tenant_id, user_id).await;
    let fulfillment = FulfillmentService::new(db.clone())
        .create_fulfillment(
            tenant_id,
            CreateFulfillmentInput {
                order_id: order.id,
                shipping_option_id: None,
                customer_id: None,
                carrier: None,
                tracking_number: None,
                items: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    let journal = FulfillmentProviderOperationJournal::new(db.clone());
    let local = journal
        .begin(BeginProviderOperation {
            tenant_id,
            fulfillment_id: fulfillment.id,
            operation: "ship".into(),
            provider_id: "manual".into(),
            idempotency_key: "local-journal-key".into(),
            request_payload: json!({"test": "local-journal-request"}),
        })
        .await
        .unwrap();
    assert!(
        journal
            .claim_execution(tenant_id, local.id)
            .await
            .unwrap()
            .is_some()
    );
    verify_quarantine_routing(&db, tenant_id, user_id, local.id).await;

    let request = || {
        Request::builder()
            .uri("/admin/fulfillment-provider-operations/reconciliation?limit=0")
            .body(Body::empty())
            .unwrap()
    };
    let denied = auth_context(tenant_id, user_id);
    let mut allowed = denied.clone();
    allowed.permissions.push(Permission::FULFILLMENTS_MANAGE);
    let native = rest_router(
        &db,
        tenant_context(tenant_id),
        allowed.clone(),
        in_process_fulfillment_read_port(db.clone()),
    )
    .oneshot(request())
    .await
    .unwrap();
    assert_eq!(native.status(), StatusCode::OK);
    let native = to_bytes(native.into_body(), usize::MAX).await.unwrap();
    assert!(!String::from_utf8_lossy(&native).contains("local-journal-"));
    let native: Value = serde_json::from_slice(&native).unwrap();
    assert_eq!(native[0]["id"], local.id.to_string());
    assert_eq!(native[0]["error_present"], true);
    assert!(native[0].get("tenant_id").is_none());

    let now = chrono::Utc::now().fixed_offset();
    let row = FulfillmentReconciliationOperation {
        id: Uuid::new_v4(),
        tenant_id,
        fulfillment_id: Uuid::new_v4(),
        operation: "ship".into(),
        provider_id: "selected-carrier".into(),
        status: "reconciliation_required".into(),
        provider_reference: None,
        provider_result_present: false,
        error_present: true,
        created_at: now,
        updated_at: now,
        provider_completed_at: None,
        committed_at: None,
    };
    let selected = Arc::new(ScriptedFulfillmentReadPort {
        reconciliation_items: vec![row.clone()],
        ..ScriptedFulfillmentReadPort::recording()
    });
    let forbidden = rest_router(&db, tenant_context(tenant_id), denied, selected.clone())
        .oneshot(request())
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    assert!(selected.calls().is_empty());
    let response = rest_router(
        &db,
        tenant_context(tenant_id),
        allowed.clone(),
        selected.clone(),
    )
    .oneshot(request())
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(payload[0]["id"], row.id.to_string());
    let calls = selected.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].context.tenant_id, tenant_id.to_string());
    assert_eq!(calls[0].context.actor.id, user_id.to_string());
    assert_eq!(
        calls[0].context.claims,
        vec![Permission::FULFILLMENTS_MANAGE.to_string()]
    );
    assert!(calls[0].context.idempotency_key.is_none());

    let foreign = Arc::new(ScriptedFulfillmentReadPort {
        reconciliation_items: vec![FulfillmentReconciliationOperation {
            tenant_id: Uuid::new_v4(),
            ..row
        }],
        ..ScriptedFulfillmentReadPort::recording()
    });
    let response = rest_router(&db, tenant_context(tenant_id), allowed.clone(), foreign)
        .oneshot(request())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let refusing = Arc::new(ScriptedFulfillmentReadPort::failing(
        PortError::unavailable("fulfillment.owner_offline", OWNER_SENTINEL),
    ));
    let response = rest_router(&db, tenant_context(tenant_id), allowed, refusing)
        .oneshot(request())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let payload = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(!String::from_utf8_lossy(&payload).contains(OWNER_SENTINEL));
    verify_resolution_routing(&db, tenant_id, user_id, local.id, &fulfillment).await;
}

#[derive(Default)]
struct RefuseFulfillmentResolution(
    Mutex<
        Vec<(
            PortContext,
            rustok_fulfillment::ResolveFulfillmentProviderOperationRequest,
        )>,
    >,
    Mutex<
        Vec<(
            PortContext,
            rustok_fulfillment::QuarantineStaleFulfillmentOperationsRequest,
        )>,
    >,
);

#[async_trait]
impl rustok_fulfillment::FulfillmentAdminCommandPort for RefuseFulfillmentResolution {
    async fn ship_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::ShipAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        panic!("confirmation cannot ship")
    }
    async fn deliver_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::DeliverAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        panic!("confirmation cannot deliver")
    }
    async fn reopen_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::ReopenAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        panic!("confirmation cannot reopen")
    }
    async fn reship_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::ReshipAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        panic!("confirmation cannot reship")
    }
    async fn cancel_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::CancelAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        panic!("confirmation cannot cancel")
    }
    async fn quarantine_stale_provider_operations(
        &self,
        context: PortContext,
        request: rustok_fulfillment::QuarantineStaleFulfillmentOperationsRequest,
    ) -> Result<u64, PortError> {
        self.1.lock().unwrap().push((context, request));
        Err(PortError::unavailable(
            "fulfillment.owner_offline",
            OWNER_SENTINEL,
        ))
    }

    async fn resolve_provider_operation(
        &self,
        context: PortContext,
        request: rustok_fulfillment::ResolveFulfillmentProviderOperationRequest,
    ) -> Result<rustok_fulfillment::FulfillmentReconciliationOperation, PortError> {
        self.0.lock().unwrap().push((context, request));
        Err(PortError::unavailable(
            "fulfillment.owner_offline",
            OWNER_SENTINEL,
        ))
    }
}

async fn verify_quarantine_routing(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    operation_id: Uuid,
) {
    use rustok_fulfillment::{
        FulfillmentAdminCommandRuntime, FulfillmentProviderOperationJournal,
        entities::provider_operation::ActiveModel,
    };
    use sea_orm::{ActiveModelTrait, Set};

    let denied = auth_context(tenant_id, user_id);
    let mut allowed = denied.clone();
    allowed.permissions.push(Permission::FULFILLMENTS_MANAGE);
    let refused = Arc::new(RefuseFulfillmentResolution::default());
    let native = host_runtime(db, Arc::new(ScriptedFulfillmentReadPort::recording()));
    let selected = native
        .clone()
        .with_shared_value(FulfillmentAdminCommandRuntime::new(refused.clone()));
    let post = || {
        Request::builder()
            .method("POST")
            .uri("/admin/fulfillment-provider-operations/quarantine-stale")
            .header("Content-Type", "application/json")
            .header("X-Correlation-ID", "operator-quarantine")
            .body(Body::from(
                json!({"stale_after_seconds": 0, "limit": 0}).to_string(),
            ))
            .unwrap()
    };
    let journal = FulfillmentProviderOperationJournal::new(db.clone());
    let executing = journal.get(tenant_id, operation_id).await.unwrap();
    assert_eq!(executing.status, "executing");
    let response = rest_router_with_host(&selected, tenant_context(tenant_id), denied)
        .oneshot(post())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(refused.1.lock().unwrap().is_empty());

    let native_router =
        || rest_router_with_host(&native, tenant_context(tenant_id), allowed.clone());
    let count = |response: axum::response::Response| async move {
        assert_eq!(response.status(), StatusCode::OK);
        let payload = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice::<Value>(&payload).unwrap()["quarantined"].clone()
    };
    assert_eq!(
        count(native_router().oneshot(post()).await.unwrap()).await,
        0
    );
    assert_eq!(
        journal.get(tenant_id, operation_id).await.unwrap(),
        executing
    );

    // Age only the fixture row, without sleeping or contacting a provider.
    let mut stale: ActiveModel = executing.into();
    stale.updated_at = Set((chrono::Utc::now() - chrono::Duration::minutes(5)).fixed_offset());
    let stale = stale.update(db).await.unwrap();
    let response = rest_router_with_host(&selected, tenant_context(tenant_id), allowed.clone())
        .oneshot(post())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(journal.get(tenant_id, operation_id).await.unwrap(), stale);
    {
        let calls = refused.1.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0.actor.id, user_id.to_string());
        assert_eq!(calls[0].0.tenant_id, tenant_id.to_string());
        assert_eq!(calls[0].0.correlation_id, "operator-quarantine");
        assert_eq!(calls[0].1.limit, 1);
        assert_eq!(calls[0].1.stale_after_seconds, 60);
    }
    assert_eq!(
        count(native_router().oneshot(post()).await.unwrap()).await,
        1
    );
    let quarantined = journal.get(tenant_id, operation_id).await.unwrap();
    assert_eq!(quarantined.status, "reconciliation_required");
    assert_eq!(quarantined.idempotency_key, stale.idempotency_key);
    assert_eq!(quarantined.request_payload, stale.request_payload);
    assert!(
        journal
            .claim_execution(tenant_id, operation_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        count(native_router().oneshot(post()).await.unwrap()).await,
        0
    );
}

async fn verify_resolution_routing(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    operation_id: Uuid,
    fulfillment: &FulfillmentResponse,
) {
    use rustok_fulfillment::{
        FulfillmentAdminCommandRuntime, FulfillmentProviderOperationJournal,
        FulfillmentProviderResolution, FulfillmentService,
    };
    let permission = Permission::FULFILLMENTS_MANAGE;
    let denied = auth_context(tenant_id, user_id);
    let mut allowed = denied.clone();
    allowed.permissions.push(permission);
    let refuse = Arc::new(RefuseFulfillmentResolution::default());
    let host = host_runtime(db, Arc::new(ScriptedFulfillmentReadPort::recording()));
    let selected = host
        .clone()
        .with_shared_value(FulfillmentAdminCommandRuntime::new(refuse.clone()));
    let failed = json!({ "reason": "operator verified no provider effect" });
    let succeeded = json!({ "provider_result": {
        "provider_id": "manual", "external_reference": "provider-receipt",
        "tracking_number": "test-tracking", "metadata": {},
    }});
    let post = |action: &str, body: &Value| {
        Request::builder()
            .method("POST")
            .uri(format!(
                "/admin/fulfillment-provider-operations/{operation_id}/{action}"
            ))
            .header("Content-Type", "application/json")
            .header("X-Correlation-ID", "operator-request")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let response = rest_router_with_host(&selected, tenant_context(tenant_id), denied)
        .oneshot(post("resolve-failed", &failed))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let journal = FulfillmentProviderOperationJournal::new(db.clone());
    let unknown = journal.get(tenant_id, operation_id).await.unwrap();

    for (action, body) in [
        ("resolve-failed", &failed),
        ("resolve-succeeded", &succeeded),
    ] {
        let response = rest_router_with_host(&selected, tenant_context(tenant_id), allowed.clone())
            .oneshot(post(action, body))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let payload = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(!String::from_utf8_lossy(&payload).contains(OWNER_SENTINEL));
        assert_eq!(journal.get(tenant_id, operation_id).await.unwrap(), unknown);
    }
    {
        let calls = refuse.0.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for (context, request) in calls.iter() {
            assert_eq!(context.tenant_id, tenant_id.to_string());
            assert_eq!(context.actor.id, user_id.to_string());
            assert_eq!(context.correlation_id, "operator-request");
            assert_eq!(context.claims, vec![permission.to_string()]);
            assert_eq!(request.operation_id, operation_id);
        }
        assert!(
            matches!(&calls[0].1.resolution, FulfillmentProviderResolution::Failed { reason } if reason == "operator verified no provider effect")
        );
        assert!(
            matches!(&calls[1].1.resolution, FulfillmentProviderResolution::Succeeded { provider_result } if provider_result.external_reference.as_deref() == Some("provider-receipt"))
        );
    }

    let native = || rest_router_with_host(&host, tenant_context(tenant_id), allowed.clone());
    let response = native()
        .oneshot(post("resolve-failed", &failed))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let requeued = journal.get(tenant_id, operation_id).await.unwrap();
    assert_eq!(requeued.status, "pending");
    assert_eq!(requeued.idempotency_key, unknown.idempotency_key);
    assert_eq!(requeued.request_payload, unknown.request_payload);
    assert!(
        journal
            .claim_execution(tenant_id, operation_id)
            .await
            .unwrap()
            .is_some()
    );
    journal
        .mark_reconciliation_required(tenant_id, operation_id, "second unknown fixture")
        .await
        .unwrap();
    let response = native()
        .oneshot(post("resolve-succeeded", &succeeded))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(response["status"], "provider_succeeded");
    assert_eq!(response["provider_result_present"], true);
    assert!(response.get("provider_result").is_none());
    let recorded = journal.get(tenant_id, operation_id).await.unwrap();
    let response = native()
        .oneshot(post("resolve-failed", &failed))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        journal.get(tenant_id, operation_id).await.unwrap(),
        recorded
    );
    assert!(recorded.committed_at.is_none());
    assert_eq!(
        FulfillmentService::new(db.clone())
            .get_fulfillment(tenant_id, fulfillment.id)
            .await
            .unwrap()
            .status,
        fulfillment.status
    );
}

struct StorefrontCustomerOwner {
    reply: Result<rustok_customer_ports::CustomerResponse, PortError>,
    calls: Mutex<Vec<(PortContext, Uuid)>>,
}

#[async_trait]
impl rustok_customer_ports::CustomerReadPort for StorefrontCustomerOwner {
    async fn read_customer_projection(
        &self,
        _: PortContext,
        _: rustok_customer_ports::CustomerProjectionRequest,
    ) -> Result<rustok_customer_ports::CustomerResponse, PortError> {
        panic!("storefront identity must use the authenticated user")
    }

    async fn read_customer_projection_by_user(
        &self,
        context: PortContext,
        request: rustok_customer_ports::CustomerUserProjectionRequest,
    ) -> Result<rustok_customer_ports::CustomerResponse, PortError> {
        self.calls.lock().unwrap().push((context, request.user_id));
        self.reply.clone()
    }

    async fn list_customer_projections(
        &self,
        _: PortContext,
        _: rustok_customer_ports::CustomerListProjectionRequest,
    ) -> Result<rustok_customer_ports::CustomerListProjectionResponse, PortError> {
        panic!("storefront identity must not list customers")
    }

    async fn list_profile_enrichment(
        &self,
        _: PortContext,
        _: rustok_customer_ports::CustomerProfileEnrichmentRequest,
    ) -> Result<Vec<rustok_customer_ports::CustomerProfileEnrichment>, PortError> {
        panic!("storefront identity does not require profile enrichment")
    }
}

#[tokio::test]
async fn storefront_rest_uses_selected_customer_for_identity_and_does_not_fall_back() {
    use rustok_customer::{CustomerService, dto::CreateCustomerInput};
    use rustok_customer_ports::CustomerReadPort;

    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let local = CustomerService::new(db.clone())
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                email: "local@example.test".into(),
                first_name: None,
                last_name: None,
                phone: None,
                locale: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()));
    let request = |path: &str| {
        Request::builder()
            .uri(path)
            .header("X-Correlation-ID", "customer-request")
            .body(Body::empty())
            .unwrap()
    };
    let app = |host: &HostRuntimeContext| {
        rest_router_with_host(
            host,
            tenant_context(tenant_id),
            auth_context(tenant_id, user_id),
        )
    };

    let response = app(&host)
        .oneshot(request("/store/customers/me"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let selected_id = Uuid::new_v4();
    let response_for = |tenant_id, user_id| rustok_customer_ports::CustomerResponse {
        id: selected_id,
        tenant_id,
        user_id: Some(user_id),
        email: "selected@example.test".into(),
        ..local.clone()
    };
    let selected = Arc::new(StorefrontCustomerOwner {
        reply: Ok(response_for(tenant_id, user_id)),
        calls: Mutex::default(),
    });
    let selected_host = host
        .clone()
        .with_shared_value::<Arc<dyn CustomerReadPort>>(selected.clone());
    let response = app(&selected_host)
        .oneshot(request("/store/customers/me"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(payload["id"], selected_id.to_string());
    assert_ne!(payload["id"], local.id.to_string());
    {
        let calls = selected.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0.tenant_id, tenant_id.to_string());
        assert_eq!(calls[0].0.actor.id, user_id.to_string());
        assert_eq!(calls[0].0.locale, "ru-RU");
        assert_eq!(calls[0].0.correlation_id, "customer-request");
        assert_eq!(calls[0].1, user_id);
    }
    let cart_path = format!("/store/carts/{}", Uuid::new_v4());
    let order_path = format!("/store/orders/{}", Uuid::new_v4());
    for (reply, status) in [
        (
            Ok(response_for(Uuid::new_v4(), user_id)),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            Ok(response_for(tenant_id, Uuid::new_v4())),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            Err(PortError::forbidden(OWNER_SENTINEL, OWNER_SENTINEL)),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let owner = Arc::new(StorefrontCustomerOwner {
            reply,
            calls: Mutex::default(),
        });
        let invalid_host = host
            .clone()
            .with_shared_value::<Arc<dyn CustomerReadPort>>(owner.clone());
        for path in [
            "/store/customers/me",
            cart_path.as_str(),
            order_path.as_str(),
        ] {
            let response = app(&invalid_host).oneshot(request(path)).await.unwrap();
            assert_eq!(response.status(), status, "{path}");
            let payload = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let body = String::from_utf8_lossy(&payload);
            assert!(!body.contains(OWNER_SENTINEL) && !body.contains("selected@example.test"));
        }
        assert_eq!(owner.calls.lock().unwrap().len(), 3);
    }
}

#[tokio::test]
async fn embedded_fulfillment_buyer_moves_from_local_customer_to_the_order() {
    use rustok_customer::{CustomerService, dto::CreateCustomerInput};
    use rustok_customer_ports::CustomerReadPort;
    use rustok_fulfillment::{FulfillmentError, dto::CreateFulfillmentInput};

    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    // The general Commerce fixture creates entity tables. Apply the real ownership
    // guard explicitly for this test, as the installed schema does.
    rustok_fulfillment::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20260713_000109_enforce_fulfillment_integrity")
        .expect("Fulfillment ownership migration")
        .up(&sea_orm_migration::SchemaManager::new(&db))
        .await
        .unwrap();

    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let local = CustomerService::new(db.clone())
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                email: "embedded@example.test".into(),
                first_name: None,
                last_name: None,
                phone: None,
                locale: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    let external = rustok_customer_ports::CustomerResponse {
        id: Uuid::new_v4(),
        ..local.clone()
    };
    let external_id = external.id;
    let port: Arc<dyn CustomerReadPort> = Arc::new(StorefrontCustomerOwner {
        reply: Ok(external),
        calls: Mutex::default(),
    });
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(port);
    let response = rest_router_with_host(
        &host,
        tenant_context(tenant_id),
        auth_context(tenant_id, user_id),
    )
    .oneshot(
        Request::builder()
            .uri("/store/customers/me")
            .body(Body::empty())
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let buyer: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(buyer["id"], external_id.to_string());

    let orders = OrderService::new(db.clone(), mock_non_durable_event_bus()).with_native_runtime(
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    let fulfillment = rustok_fulfillment::services::FulfillmentService::new(db.clone());
    for (customer_id, stored) in [(local.id, true), (external_id, false)] {
        let order = orders
            .create_order(
                tenant_id,
                user_id,
                CreateOrderInput {
                    customer_id: Some(customer_id),
                    currency_code: "usd".into(),
                    shipping_total: Decimal::ZERO,
                    line_items: vec![CreateOrderLineItemInput {
                        product_id: None,
                        variant_id: None,
                        fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                        shipping_profile_slug: Some("default".into()),
                        seller_id: None,
                        sku: None,
                        title: "Storage boundary fixture".into(),
                        quantity: 1,
                        unit_price: Decimal::ONE,
                        metadata: json!({}),
                    }],
                    adjustments: vec![],
                    tax_lines: vec![],
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
        let input = CreateFulfillmentInput {
            order_id: order.id,
            shipping_option_id: None,
            customer_id: Some(customer_id),
            carrier: None,
            tracking_number: None,
            items: None,
            metadata: json!({}),
        };
        let result = fulfillment
            .create_fulfillment(tenant_id, input.clone())
            .await;
        if stored {
            assert_eq!(result.unwrap().customer_id, Some(customer_id));
        } else {
            assert!(
                matches!(result, Err(FulfillmentError::Database(ref error))
                    if error.to_string().contains("fulfillment customer tenant mismatch")),
                "the historical guard must reject the external-only identity: {result:?}"
            );
            rustok_fulfillment::migrations::migrations()
                .into_iter()
                .find(|migration| {
                    migration.name() == "m20261218_000123_bind_fulfillment_buyer_to_order"
                })
                .expect("buyer snapshot migration")
                .up(&sea_orm_migration::SchemaManager::new(&db))
                .await
                .unwrap();
            let created = fulfillment
                .create_fulfillment(tenant_id, input.clone())
                .await
                .unwrap();
            assert_eq!(created.customer_id, Some(external_id));
            for wrong_buyer in [None, Some(local.id)] {
                let result = fulfillment
                    .create_fulfillment(
                        tenant_id,
                        CreateFulfillmentInput {
                            customer_id: wrong_buyer,
                            ..input.clone()
                        },
                    )
                    .await;
                assert!(
                    matches!(result, Err(FulfillmentError::Database(ref error))
                        if error.to_string().contains("fulfillment buyer does not match the order")),
                    "same-tenant substitution or guest downgrade must fail: {result:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn graphql_storefront_customer_lookup_fails_closed_before_cart_access_or_creation() {
    use rustok_customer::{CustomerService, dto::CreateCustomerInput};
    use rustok_customer_ports::CustomerReadPort;

    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    enable_module(&db, tenant_id, "commerce").await;
    enable_module(&db, tenant_id, "cart").await;
    let local = CustomerService::new(db.clone())
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                email: "local@example.test".into(),
                first_name: None,
                last_name: None,
                phone: None,
                locale: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()));
    let schema = |selected: HostRuntimeContext, inputs: HostRuntimeContext, authenticated: bool| {
        let mounted = rustok_commerce::graphql_runtime::attach_schema_data(
            &GraphqlRuntimeInputs::new(selected),
        )
        .unwrap();
        let inputs = inputs.with_shared_value(buyer_fixture_policy(&db));
        let builder = Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(db.clone())
        .data(tenant_context(tenant_id))
        .data(request_context(tenant_id))
        .data(mock_non_durable_event_bus())
        .data(mounted)
        .data(GraphqlRuntimeInputs::new(inputs));
        if authenticated {
            builder.data(auth_context(tenant_id, user_id)).finish()
        } else {
            builder.finish()
        }
    };
    let me = "{ storefrontMe { id email } }";
    let local_inputs = host
        .clone()
        .with_shared_value(rustok_customer::in_process_customer_read_port(db.clone()));
    let missing = schema(host.clone(), local_inputs.clone(), true);
    // The mounted binding is authoritative even when alternate inputs contain a local provider.
    let result = response_json(&missing.execute(me).await);
    assert_eq!(
        result["errors"][0]["extensions"]["code"],
        "CUSTOMER_TEMPORARILY_UNAVAILABLE"
    );

    let selected_id = Uuid::new_v4();
    let selected = Arc::new(StorefrontCustomerOwner {
        reply: Ok(rustok_customer_ports::CustomerResponse {
            id: selected_id,
            email: "selected@example.test".into(),
            ..local.clone()
        }),
        calls: Mutex::default(),
    });
    let bound = host
        .clone()
        .with_shared_value::<Arc<dyn CustomerReadPort>>(selected.clone());
    let result = response_json(&schema(bound, local_inputs.clone(), true).execute(me).await);
    assert_eq!(
        result["data"]["storefrontMe"]["id"],
        selected_id.to_string()
    );
    {
        let calls = selected.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0.tenant_id, tenant_id.to_string());
        assert_eq!(calls[0].0.actor.id, user_id.to_string());
        assert_eq!(calls[0].0.locale, "ru-RU");
        assert_eq!(calls[0].0.correlation_id, "test-correlation-id");
        assert_eq!(calls[0].1, user_id);
    }

    let (cart, token) = guest_cart_for_port_test(&db, tenant_id).await;
    let cart_query = format!(r#"{{ storefrontCart(id: "{}") {{ id }} }}"#, cart.id);
    let create =
        r#"mutation { createStorefrontCart(input: { currencyCode: "EUR" }) { cart { id } } }"#;
    for reply in [
        Ok(rustok_customer_ports::CustomerResponse {
            tenant_id: Uuid::new_v4(),
            ..local.clone()
        }),
        Ok(rustok_customer_ports::CustomerResponse {
            user_id: Some(Uuid::new_v4()),
            ..local.clone()
        }),
    ] {
        let foreign = Arc::new(StorefrontCustomerOwner {
            reply,
            calls: Mutex::default(),
        });
        let bound = host
            .clone()
            .with_shared_value::<Arc<dyn CustomerReadPort>>(foreign.clone());
        let mounted = schema(bound, local_inputs.clone(), true);
        for document in [me, cart_query.as_str(), create] {
            let result = response_json(&mounted.execute(document).await);
            assert_eq!(
                result["errors"][0]["extensions"]["code"], "CUSTOMER_OPERATION_FAILED",
                "{result}"
            );
            assert!(!result.to_string().contains("local@example.test"));
        }
        assert_eq!(foreign.calls.lock().unwrap().len(), 3);
    }
    let guest = schema(host.clone(), host, false);
    let read = rustok_cart::with_guest_cart_request_scope(token, guest.execute(cart_query)).await;
    assert_eq!(
        response_json(&read)["data"]["storefrontCart"]["id"],
        cart.id.to_string()
    );
}

#[tokio::test]
async fn native_cart_customer_lookup_only_allows_guest_or_confirmed_missing_identity() {
    use rustok_commerce::resolve_host_storefront_customer_id;
    use rustok_customer_ports::{CustomerReadPort, CustomerResponse};

    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let customer_id = Uuid::new_v4();
    let auth = auth_context(tenant_id, user_id);
    let mut request = request_context(tenant_id);
    request.channel_slug = Some("web".into());
    let empty_host = HostRuntimeContext::new(DatabaseConnection::default());
    assert_eq!(
        resolve_host_storefront_customer_id(&empty_host, tenant_id, &request, None)
            .await
            .unwrap(),
        None
    );
    let unavailable =
        resolve_host_storefront_customer_id(&empty_host, tenant_id, &request, Some(&auth))
            .await
            .unwrap_err();
    assert_eq!(unavailable.kind, PortErrorKind::Unavailable);

    let now = chrono::Utc::now();
    let selected = Arc::new(StorefrontCustomerOwner {
        reply: Ok(CustomerResponse {
            id: customer_id,
            tenant_id,
            user_id: Some(user_id),
            email: "selected@example.test".into(),
            first_name: None,
            last_name: None,
            phone: None,
            locale: None,
            metadata: json!({}),
            created_at: now,
            updated_at: now,
        }),
        calls: Mutex::default(),
    });
    let host = empty_host
        .clone()
        .with_shared_value::<Arc<dyn CustomerReadPort>>(selected.clone());
    assert_eq!(
        resolve_host_storefront_customer_id(&host, tenant_id, &request, Some(&auth))
            .await
            .unwrap(),
        Some(customer_id)
    );
    assert!(
        resolve_host_storefront_customer_id(&host, tenant_id, &request, None)
            .await
            .unwrap()
            .is_none()
    );
    let wrong_auth = auth_context(Uuid::new_v4(), user_id);
    assert_eq!(
        resolve_host_storefront_customer_id(&host, tenant_id, &request, Some(&wrong_auth))
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden,
    );
    {
        let calls = selected.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0.actor.id, user_id.to_string());
        assert_eq!(calls[0].0.channel.as_deref(), Some("web"));
        assert_eq!(calls[0].0.locale, "ru-RU");
        assert_eq!(calls[0].0.correlation_id, "test-correlation-id");
        assert_eq!(calls[0].1, user_id);
    }

    for (code, missing) in [
        ("customer.customer_by_user_not_found", true),
        ("customer.customer_not_found", false),
    ] {
        let provider = Arc::new(StorefrontCustomerOwner {
            reply: Err(PortError::not_found(code, OWNER_SENTINEL)),
            calls: Mutex::default(),
        });
        let host = empty_host
            .clone()
            .with_shared_value::<Arc<dyn CustomerReadPort>>(provider);
        let result =
            resolve_host_storefront_customer_id(&host, tenant_id, &request, Some(&auth)).await;
        if missing {
            assert_eq!(result.unwrap(), None);
        } else {
            assert_eq!(result.unwrap_err().kind, PortErrorKind::NotFound);
        }
    }
}

#[path = "support/product_reference.rs"]
pub mod product_reference;

// Selected Order reads are exercised through the actual GraphQL resolver
// both with mounted runtime data and with explicitly composed host inputs.
mod selected_order_query_projection {
    use super::*;
    use rustok_order_ports::*;

    struct Probe {
        row: Result<OrderResponse, PortError>,
        calls: Arc<Mutex<Vec<(PortContext, &'static str)>>>,
        repeat: bool,
    }

    #[async_trait]
    impl OrderReadPort for Probe {
        async fn read_order_line_inventory_bindings(
            &self,
            _: PortContext,
            _: ReadOrderLineInventoryBindingsRequest,
        ) -> Result<OrderLineInventoryBindingsSnapshot, PortError> {
            panic!("unrelated inventory read");
        }
        async fn read_order_projection(
            &self,
            context: PortContext,
            _: ReadOrderProjectionRequest,
        ) -> Result<OrderResponse, PortError> {
            self.calls.lock().unwrap().push((context, "detail"));
            self.row.clone()
        }
        async fn list_order_projections(
            &self,
            context: PortContext,
            _: ListOrderProjectionsRequest,
        ) -> Result<OrderProjectionPage, PortError> {
            self.calls.lock().unwrap().push((context, "list"));
            let row = self.row.clone()?;
            let items = if self.repeat {
                vec![row.clone(), row]
            } else {
                vec![row]
            };
            Ok(OrderProjectionPage {
                total: items.len() as u64,
                items,
            })
        }
        async fn read_order_return_projection(
            &self,
            _: PortContext,
            _: ReadOrderReturnProjectionRequest,
        ) -> Result<OrderReturnResponse, PortError> {
            panic!("unrelated return detail");
        }
        async fn list_order_return_projections(
            &self,
            _: PortContext,
            _: ListOrderReturnProjectionsRequest,
        ) -> Result<OrderReturnProjectionPage, PortError> {
            panic!("unrelated return list");
        }
        async fn read_order_change_projection(
            &self,
            _: PortContext,
            _: ReadOrderChangeProjectionRequest,
        ) -> Result<OrderChangeResponse, PortError> {
            panic!("unrelated change detail");
        }
        async fn list_order_change_projections(
            &self,
            _: PortContext,
            _: ListOrderChangeProjectionsRequest,
        ) -> Result<OrderChangeProjectionPage, PortError> {
            panic!("unrelated change list");
        }
    }

    #[tokio::test]
    async fn selected_order_query_proves_scope_and_never_rebuilds_withdrawn_owner() {
        let db = setup_test_db().await;
        support::ensure_commerce_schema(&db).await;
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id).await;
        let events = mock_non_durable_event_bus();
        let order = OrderService::new(db.clone(), events.clone())
            .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )))
            .create_order(
                tenant_id,
                user_id,
                CreateOrderInput {
                    customer_id: None,
                    currency_code: "usd".into(),
                    shipping_total: Decimal::ZERO,
                    line_items: vec![CreateOrderLineItemInput {
                        product_id: None,
                        variant_id: None,
                        fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                        shipping_profile_slug: Some("default".into()),
                        seller_id: None,
                        sku: None,
                        title: "selected owner probe".into(),
                        quantity: 1,
                        unit_price: Decimal::ONE,
                        metadata: json!({}),
                    }],
                    adjustments: vec![],
                    tax_lines: vec![],
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
        let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
            .with_shared_value(buyer_fixture_policy(&db));
        let mut request = request_context(tenant_id);
        request.user_id = Some(user_id);
        request.channel_slug = Some("web".into());
        let query = format!(r#"{{ orders(tenantId:"{tenant_id}") {{ items {{ id }} total }} }}"#);
        let detail = format!(
            r#"{{ order(tenantId:"{tenant_id}", id:"{}") {{ order {{ id }} }} }}"#,
            order.id
        );
        let schema = |host: HostRuntimeContext, mounted: bool| {
            let inputs = GraphqlRuntimeInputs::new(host);
            let builder = Schema::build(
                CommerceQuery,
                CommerceMutation::default(),
                EmptySubscription,
            )
            .data(db.clone())
            .data(events.clone())
            .data(tenant_context(tenant_id))
            .data(request.clone())
            .data(auth_context(tenant_id, user_id));
            if mounted {
                builder
                    .data(rustok_commerce::graphql_runtime::attach_schema_data(&inputs).unwrap())
                    .data(inputs)
                    .finish()
            } else {
                builder.data(inputs).finish()
            }
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let selected: Arc<dyn OrderReadPort> = Arc::new(Probe {
            row: Ok(order.clone()),
            calls: calls.clone(),
            repeat: false,
        });
        for mounted in [false, true] {
            let result = schema(
                host.clone().with_shared_value(Some(selected.clone())),
                mounted,
            )
            .execute(GraphqlRequest::new(query.clone()))
            .await;
            assert!(result.errors.is_empty(), "{:?}", result.errors);
            assert_eq!(
                response_json(&result)["data"]["orders"]["items"][0]["id"],
                json!(order.id)
            );

            let count = calls.lock().unwrap().len();
            let withheld = host
                .clone()
                .with_shared_value(selected.clone())
                .with_shared_value(None::<Arc<dyn OrderReadPort>>);
            let result = schema(withheld, mounted)
                .execute(GraphqlRequest::new(query.clone()))
                .await;
            assert_eq!(
                response_json(&result)["errors"][0]["extensions"]["code"],
                "ORDER_TEMPORARILY_UNAVAILABLE"
            );
            assert_eq!(calls.lock().unwrap().len(), count);
        }
        {
            let calls = calls.lock().unwrap();
            assert_eq!(calls.len(), 2);
            for (context, op) in calls.iter() {
                assert_eq!(*op, "list");
                assert_eq!(context.tenant_id, tenant_id.to_string());
                assert_eq!(context.actor.id, user_id.to_string());
                assert_eq!(context.channel.as_deref(), Some("web"));
                assert_eq!(context.locale, "ru-RU");
                assert_eq!(context.deadline_ms, Some(2000));
            }
        }
        for (row, repeat, query_to_run) in [
            (
                Ok(OrderResponse {
                    tenant_id: Uuid::new_v4(),
                    ..order.clone()
                }),
                false,
                detail.clone(),
            ),
            (
                Ok(OrderResponse {
                    id: Uuid::new_v4(),
                    ..order.clone()
                }),
                false,
                detail.clone(),
            ),
            (Ok(order.clone()), true, query.clone()),
        ] {
            let forged: Arc<dyn OrderReadPort> = Arc::new(Probe {
                row,
                calls: Arc::new(Mutex::new(vec![])),
                repeat,
            });
            let result = schema(host.clone().with_shared_value(Some(forged)), false)
                .execute(GraphqlRequest::new(query_to_run))
                .await;
            assert_eq!(
                response_json(&result)["errors"][0]["extensions"]["code"],
                "ORDER_OPERATION_FAILED"
            );
        }
        let missing: Arc<dyn OrderReadPort> = Arc::new(Probe {
            row: Err(PortError::not_found("owner.not_found", OWNER_SENTINEL)),
            calls: Arc::new(Mutex::new(vec![])),
            repeat: false,
        });
        let result = schema(host.clone().with_shared_value(Some(missing)), false)
            .execute(GraphqlRequest::new(detail.clone()))
            .await;
        assert!(result.errors.is_empty());
        assert!(response_json(&result)["data"]["order"].is_null());
        let unavailable: Arc<dyn OrderReadPort> = Arc::new(Probe {
            row: Err(PortError::unavailable("owner.internal", OWNER_SENTINEL)),
            calls: Arc::new(Mutex::new(vec![])),
            repeat: false,
        });
        let result = schema(host.with_shared_value(Some(unavailable)), false)
            .execute(GraphqlRequest::new(detail))
            .await;
        let payload = response_json(&result);
        assert_eq!(
            payload["errors"][0]["extensions"]["code"],
            "ORDER_TEMPORARILY_UNAVAILABLE"
        );
        assert_eq!(payload["errors"][0]["extensions"]["retryable"], true);
        assert!(!payload.to_string().contains(OWNER_SENTINEL));
    }
}

#[tokio::test]
async fn selected_order_commands_do_not_reconstruct_withdrawn_owner() {
    use rustok_order_ports::{OrderAdminCommandPort, OrderPostOrderCommandPort};
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let missing_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let events = mock_non_durable_event_bus();
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(buyer_fixture_policy(&db));
    let mut request = request_context(tenant_id);
    request.user_id = Some(user_id);
    let mut auth = auth_context(tenant_id, user_id);
    auth.permissions.push(Permission::ORDERS_UPDATE);
    let admin = rustok_order::in_process_order_admin_command_port_with_runtime(
        db.clone(),
        events.clone(),
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    let post = rustok_order::in_process_order_post_order_command_port(db.clone(), events.clone());
    let host = host
        .with_shared_value(admin.clone())
        .with_shared_value(post.clone());
    let mark = format!(
        r#"mutation {{ markOrderPaid(tenantId:"{tenant_id}", userId:"{user_id}", id:"{missing_id}", input:{{paymentId:"probe",paymentMethod:"manual"}}) {{ id }} }}"#
    );
    let cancel = format!(
        r#"mutation {{ cancelOrderChange(tenantId:"{tenant_id}", id:"{missing_id}", input:{{reason:"probe"}}) {{ id }} }}"#
    );
    for mounted in [false, true] {
        for withheld in [false, true] {
            let host = if withheld {
                host.clone()
                    .with_shared_value(None::<Arc<dyn OrderAdminCommandPort>>)
                    .with_shared_value(None::<Arc<dyn OrderPostOrderCommandPort>>)
            } else {
                host.clone()
            };
            let inputs = GraphqlRuntimeInputs::new(host);
            let builder = Schema::build(
                CommerceQuery,
                CommerceMutation::default(),
                EmptySubscription,
            )
            .data(db.clone())
            .data(tenant_context(tenant_id))
            .data(request.clone())
            .data(auth.clone());
            let schema = if mounted {
                builder
                    .data(rustok_commerce::graphql_runtime::attach_schema_data(&inputs).unwrap())
                    .data(inputs)
                    .finish()
            } else {
                builder.data(inputs).finish()
            };
            let expected = if withheld {
                "ORDER_TEMPORARILY_UNAVAILABLE"
            } else {
                "ORDER_RESOURCE_NOT_FOUND"
            };
            for query in [&mark, &cancel] {
                let response = schema.execute(GraphqlRequest::new(query.clone())).await;
                assert_eq!(
                    response_json(&response)["errors"][0]["extensions"]["code"],
                    expected,
                    "{:?}",
                    response.errors
                );
            }
        }
    }
}

mod selected_payment_query_projection {
    use super::*;
    use rustok_payment_ports::*;

    struct Probe {
        row: Result<PaymentCollectionResponse, PortError>,
        calls: Arc<Mutex<Vec<PortContext>>>,
        duplicate: bool,
    }

    #[async_trait]
    impl PaymentAdminReadPort for Probe {
        async fn list_payment_collection_projections(
            &self,
            context: PortContext,
            _: ListPaymentCollectionProjectionsRequest,
        ) -> Result<PaymentCollectionProjectionPage, PortError> {
            self.calls.lock().unwrap().push(context);
            let row = self.row.clone()?;
            let items = if self.duplicate {
                vec![row.clone(), row]
            } else {
                vec![row]
            };
            Ok(PaymentCollectionProjectionPage {
                total: items.len() as u64,
                items,
            })
        }
        async fn read_payment_collection_projection(
            &self,
            context: PortContext,
            _: ReadPaymentCollectionProjectionRequest,
        ) -> Result<PaymentCollectionResponse, PortError> {
            self.calls.lock().unwrap().push(context);
            self.row.clone()
        }
        async fn list_refund_projections(
            &self,
            _: PortContext,
            _: ListRefundProjectionsRequest,
        ) -> Result<RefundProjectionPage, PortError> {
            panic!("collection read must not call a refund projection")
        }
        async fn read_refund_projection(
            &self,
            _: PortContext,
            _: ReadRefundProjectionRequest,
        ) -> Result<RefundResponse, PortError> {
            panic!("collection read must not call refund detail")
        }
    }

    #[tokio::test]
    async fn selected_payment_projection_is_direct_and_withdrawal_beats_stale_runtime() {
        let db = setup_test_db().await;
        support::ensure_commerce_schema(&db).await;
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id).await;
        let row = rustok_payment::PaymentService::new(db.clone())
            .create_collection(
                tenant_id,
                CreatePaymentCollectionInput {
                    cart_id: None,
                    order_id: None,
                    customer_id: None,
                    currency_code: "EUR".into(),
                    amount: Decimal::ONE,
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
        let base = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
            .with_shared_value(buyer_fixture_policy(&db));
        let mut request = request_context(tenant_id);
        request.user_id = Some(user_id);
        request.channel_slug = Some("web".into());
        let mut auth = auth_context(tenant_id, user_id);
        auth.permissions.push(Permission::PAYMENTS_READ);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let selected: Arc<dyn PaymentAdminReadPort> = Arc::new(Probe {
            row: Ok(row.clone()),
            calls: calls.clone(),
            duplicate: false,
        });
        let list = format!(
            r#"{{ paymentCollections(tenantId:"{tenant_id}") {{ items {{ id }} total }} }}"#
        );
        let detail = format!(
            r#"{{ paymentCollection(tenantId:"{tenant_id}", id:"{}") {{ id }} }}"#,
            row.id
        );
        let schema = |host: HostRuntimeContext, mounted: bool| {
            let inputs = GraphqlRuntimeInputs::new(host);
            let builder = Schema::build(
                CommerceQuery,
                CommerceMutation::default(),
                EmptySubscription,
            )
            .data(tenant_context(tenant_id))
            .data(request.clone())
            .data(auth.clone());
            if mounted {
                builder
                    .data(rustok_commerce::graphql_runtime::attach_schema_data(&inputs).unwrap())
                    .data(inputs)
                    .finish()
            } else {
                builder.data(inputs).finish()
            }
        };
        for mounted in [false, true] {
            let result = schema(
                base.clone().with_shared_value(Some(selected.clone())),
                mounted,
            )
            .execute(GraphqlRequest::new(list.clone()))
            .await;
            assert!(result.errors.is_empty(), "{:?}", result.errors);
            assert_eq!(
                response_json(&result)["data"]["paymentCollections"]["items"][0]["id"],
                json!(row.id)
            );
            let count = calls.lock().unwrap().len();
            let withdrawn = base
                .clone()
                .with_shared_value(selected.clone())
                .with_shared_value(None::<Arc<dyn PaymentAdminReadPort>>);
            let result = schema(withdrawn, mounted)
                .execute(GraphqlRequest::new(list.clone()))
                .await;
            assert_eq!(
                response_json(&result)["errors"][0]["extensions"]["code"],
                "PAYMENT_TEMPORARILY_UNAVAILABLE"
            );
            assert_eq!(calls.lock().unwrap().len(), count);
        }
        for context in calls.lock().unwrap().iter() {
            assert_eq!(context.tenant_id, tenant_id.to_string());
            assert_eq!(context.actor.id, user_id.to_string());
            assert_eq!(context.channel.as_deref(), Some("web"));
            assert_eq!(context.locale, "ru-RU");
            assert_eq!(context.deadline_ms, Some(2000));
            assert!(
                context
                    .claims
                    .contains(&Permission::PAYMENTS_READ.to_string())
            );
        }
        for (row, duplicate, query) in [
            (
                Ok(PaymentCollectionResponse {
                    tenant_id: Uuid::new_v4(),
                    ..row.clone()
                }),
                false,
                detail.clone(),
            ),
            (
                Ok(PaymentCollectionResponse {
                    id: Uuid::new_v4(),
                    ..row.clone()
                }),
                false,
                detail.clone(),
            ),
            (Ok(row.clone()), true, list.clone()),
        ] {
            let port: Arc<dyn PaymentAdminReadPort> = Arc::new(Probe {
                row,
                duplicate,
                calls: Arc::new(Mutex::new(vec![])),
            });
            let result = schema(base.clone().with_shared_value(Some(port)), false)
                .execute(GraphqlRequest::new(query))
                .await;
            assert_eq!(
                response_json(&result)["errors"][0]["extensions"]["code"],
                "PAYMENT_RECONCILIATION_REQUIRED"
            );
        }
        let missing: Arc<dyn PaymentAdminReadPort> = Arc::new(Probe {
            row: Err(PortError::not_found("payment.not_found", OWNER_SENTINEL)),
            duplicate: false,
            calls: Arc::new(Mutex::new(vec![])),
        });
        let result = schema(base.clone().with_shared_value(Some(missing)), false)
            .execute(GraphqlRequest::new(detail.clone()))
            .await;
        assert!(result.errors.is_empty());
        assert!(response_json(&result)["data"]["paymentCollection"].is_null());
        let unavailable: Arc<dyn PaymentAdminReadPort> = Arc::new(Probe {
            row: Err(PortError::unavailable(
                "payment.owner_secret",
                OWNER_SENTINEL,
            )),
            duplicate: false,
            calls: Arc::new(Mutex::new(vec![])),
        });
        let result = schema(base.with_shared_value(Some(unavailable)), false)
            .execute(GraphqlRequest::new(detail))
            .await;
        let payload = response_json(&result);
        assert_eq!(
            payload["errors"][0]["extensions"]["code"],
            "PAYMENT_TEMPORARILY_UNAVAILABLE"
        );
        assert_eq!(payload["errors"][0]["extensions"]["retryable"], true);
        assert!(!payload.to_string().contains(OWNER_SENTINEL));
    }

    #[async_trait]
    impl PaymentAdminCollectionCommandPort for Probe {
        async fn authorize_payment_collection(
            &self,
            context: PortContext,
            _: AuthorizeAdminPaymentCollectionRequest,
        ) -> Result<PaymentCollectionResponse, PortError> {
            self.calls.lock().unwrap().push(context);
            self.row.clone()
        }
        async fn capture_payment_collection(
            &self,
            _: PortContext,
            _: CaptureAdminPaymentCollectionRequest,
        ) -> Result<PaymentCollectionResponse, PortError> {
            panic!("authorize must not capture")
        }
        async fn cancel_payment_collection(
            &self,
            _: PortContext,
            _: CancelAdminPaymentCollectionRequest,
        ) -> Result<PaymentCollectionResponse, PortError> {
            panic!("authorize must not cancel")
        }
    }

    #[tokio::test]
    async fn selected_payment_command_is_direct_and_rejects_withdrawal_or_substituted_identity() {
        let db = setup_test_db().await;
        support::ensure_commerce_schema(&db).await;
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id).await;
        let row = rustok_payment::PaymentService::new(db.clone())
            .create_collection(
                tenant_id,
                CreatePaymentCollectionInput {
                    cart_id: None,
                    order_id: None,
                    customer_id: None,
                    currency_code: "EUR".into(),
                    amount: Decimal::ONE,
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
        let base = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
            .with_shared_value(buyer_fixture_policy(&db));
        let mut request = request_context(tenant_id);
        request.user_id = Some(user_id);
        request.channel_slug = Some("web".into());
        let mut auth = auth_context(tenant_id, user_id);
        auth.permissions.push(Permission::PAYMENTS_UPDATE);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let chosen: Arc<dyn PaymentAdminCollectionCommandPort> = Arc::new(Probe {
            row: Ok(row.clone()),
            calls: calls.clone(),
            duplicate: false,
        });
        let mutation = format!(
            r#"mutation {{ authorizePaymentCollection(tenantId:"{tenant_id}",id:"{}",input:{{providerId:"manual",amount:"1.00"}}) {{ id }} }}"#,
            row.id
        );
        let schema = |host: HostRuntimeContext, mounted: bool| {
            let inputs = GraphqlRuntimeInputs::new(host);
            let builder = Schema::build(
                CommerceQuery,
                CommerceMutation::default(),
                EmptySubscription,
            )
            .data(tenant_context(tenant_id))
            .data(request.clone())
            .data(auth.clone());
            if mounted {
                builder
                    .data(rustok_commerce::graphql_runtime::attach_schema_data(&inputs).unwrap())
                    .data(inputs)
                    .finish()
            } else {
                builder.data(inputs).finish()
            }
        };
        for mounted in [false, true] {
            let result = schema(
                base.clone().with_shared_value(Some(chosen.clone())),
                mounted,
            )
            .execute(GraphqlRequest::new(mutation.clone()))
            .await;
            assert!(result.errors.is_empty(), "{:?}", result.errors);
            assert_eq!(
                response_json(&result)["data"]["authorizePaymentCollection"]["id"],
                json!(row.id)
            );
            let count = calls.lock().unwrap().len();
            let result = schema(
                base.clone()
                    .with_shared_value(chosen.clone())
                    .with_shared_value(None::<Arc<dyn PaymentAdminCollectionCommandPort>>),
                mounted,
            )
            .execute(GraphqlRequest::new(mutation.clone()))
            .await;
            assert_eq!(
                response_json(&result)["errors"][0]["extensions"]["code"],
                "PAYMENT_TEMPORARILY_UNAVAILABLE"
            );
            assert_eq!(calls.lock().unwrap().len(), count);
            let foreign: Arc<dyn PaymentAdminCollectionCommandPort> = Arc::new(Probe {
                row: Ok(PaymentCollectionResponse {
                    id: Uuid::new_v4(),
                    ..row.clone()
                }),
                calls: Arc::new(Mutex::new(vec![])),
                duplicate: false,
            });
            let result = schema(base.clone().with_shared_value(Some(foreign)), mounted)
                .execute(GraphqlRequest::new(mutation.clone()))
                .await;
            assert_eq!(
                response_json(&result)["errors"][0]["extensions"]["code"],
                "PAYMENT_RECONCILIATION_REQUIRED"
            );
        }
        for context in calls.lock().unwrap().iter() {
            assert_eq!(context.tenant_id, tenant_id.to_string());
            assert_eq!(context.actor.id, user_id.to_string());
            assert_eq!(context.channel.as_deref(), Some("web"));
            assert_eq!(context.deadline_ms, Some(2000));
            assert!(
                context
                    .claims
                    .contains(&Permission::PAYMENTS_UPDATE.to_string())
            );
        }
    }
}

async fn seed_selected_channel_for_locale_test(
    db: &DatabaseConnection,
    tenant: Uuid,
    channel: Uuid,
) {
    use sea_orm::ActiveModelTrait;
    let now = chrono::Utc::now().fixed_offset();
    rustok_channel::entities::channel::ActiveModel {
        id: sea_orm::Set(channel),
        tenant_id: sea_orm::Set(tenant),
        slug: sea_orm::Set("saved-shop".into()),
        is_active: sea_orm::Set(true),
        is_default: sea_orm::Set(false),
        settings: sea_orm::Set(json!({})),
        created_at: sea_orm::Set(now),
        updated_at: sea_orm::Set(now),
    }
    .insert(db)
    .await
    .unwrap();
}

// The page language, initial Cart locale and saved Channel default are distinct.
struct CartContextFixture {
    app: Router,
    schema: Schema<CommerceQuery, CommerceMutation, EmptySubscription>,
    owner: rustok_cart::CartService,
    tenant: Uuid,
    channel_id: Uuid,
    id: Uuid,
    token: String,
}

async fn cart_context_fixture() -> CartContextFixture {
    use rustok_channel_ports::{
        CHANNEL_LOCALE_POLICY_KEY, ChannelLocaleConfiguration, ChannelLocalePolicy,
    };
    use sea_orm::ActiveModelTrait;
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant = Uuid::new_v4();
    seed_tenant(&db, tenant).await;
    enable_module(&db, tenant, "cart").await;
    let channel_id = Uuid::new_v4();
    let now = chrono::Utc::now().fixed_offset();
    let sr = rustok_api::RuntimeLocale::new("sr-Latn-RS").unwrap();
    let en = rustok_api::RuntimeLocale::new("en").unwrap();
    rustok_channel::entities::channel::ActiveModel {
        id: sea_orm::Set(channel_id), tenant_id: sea_orm::Set(tenant),
        slug: sea_orm::Set("saved-shop".into()), is_active: sea_orm::Set(true), is_default: sea_orm::Set(false),
        settings: sea_orm::Set(json!({(CHANNEL_LOCALE_POLICY_KEY): ChannelLocaleConfiguration {
            revision: 7, policy: ChannelLocalePolicy {
                default_locale: sr.clone(), locales: vec![sr, en], fallbacks: Default::default(),
            },
        }})),
        created_at: sea_orm::Set(now), updated_at: sea_orm::Set(now),
    }.insert(&db).await.unwrap();
    let cart_runtime = support::native_cart_shipping_runtime(db.clone()).with_locale_policy(Some(
        rustok_channel::locale_policy::in_process_channel_locale_policy_transaction_port(),
    ));
    let owner = cart_runtime.cart_service(db.clone());
    let (metadata, token) = rustok_cart::prepare_guest_cart_metadata(None, json!({}));
    let cart = owner
        .create_cart_with_channel(
            tenant,
            rustok_cart::CreateCartInput {
                customer_id: None,
                email: None,
                region_id: None,
                country_code: None,
                locale_code: Some("en".into()),
                selected_shipping_option_id: None,
                currency_code: "EUR".into(),
                metadata,
            },
            Some(channel_id),
            Some("saved-shop".into()),
        )
        .await
        .unwrap();
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(Some(
            rustok_channel::locale_policy::in_process_channel_locale_policy_port(db.clone(), None),
        ))
        .with_shared_value(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()).2,
        )
        .with_shared_value(cart_runtime.storefront_port(db.clone()))
        .with_shared_value(buyer_fixture_policy(&db));
    let app = rustok_commerce::controllers::axum_router(&host)
        .unwrap()
        .layer(Extension(TenantContextExtension(tenant_context(tenant))))
        .layer(Extension(ResolvedRequestLocale {
            requested_locale: Some("ru-RU".into()),
            effective_locale: "ru-RU".into(),
        }));
    let schema = Schema::build(
        CommerceQuery,
        CommerceMutation::default(),
        EmptySubscription,
    )
    .data(db.clone())
    .data(mock_non_durable_event_bus())
    .data(tenant_context(tenant))
    .data(request_context(tenant))
    .data(GraphqlRuntimeInputs::new(host))
    .finish();

    CartContextFixture {
        app,
        schema,
        owner,
        tenant,
        channel_id,
        id: cart.id,
        token: token.unwrap(),
    }
}

#[derive(Clone, Copy)]
enum CartApi {
    Rest,
    Graphql,
}

impl CartApi {
    fn other(self) -> Self {
        match self {
            Self::Rest => Self::Graphql,
            Self::Graphql => Self::Rest,
        }
    }
}

const CHANNEL_DEFAULT: &str = "sr-Latn-RS";
const BUYER: &str = "buyer@example.com";

impl CartContextFixture {
    async fn rest(&self, input: Option<&Value>, token: Option<&str>, status: StatusCode) -> Value {
        use rustok_test_utils::response::axum::collect;
        let method = if input.is_some() { "POST" } else { "GET" };
        let body = input.map_or_else(Body::empty, |value| Body::from(value.to_string()));
        let request = Request::builder()
            .method(method)
            .uri(format!("/store/carts/{}", self.id))
            .header("content-type", "application/json")
            .body(body)
            .unwrap();
        let response = rustok_cart::with_guest_cart_request_scope(
            token.map(str::to_owned),
            self.app.clone().oneshot(request),
        )
        .await
        .unwrap();
        let response = collect(method, status, response, 1024 * 1024)
            .await
            .unwrap();
        let body: Value = response.check().json().unwrap();
        assert!(!body.to_string().contains(&self.token));
        assert!(!body.to_string().contains("__rustok_guest_cart"));
        body
    }

    async fn graphql(&self, input: Option<&Value>, token: Option<&str>) -> Value {
        const READ: &str = r#"query($id: UUID!) {
            storefrontCart(id:$id) {
                id tenant_id:tenantId channel_id:channelId channel_slug:channelSlug
                locale_code:localeCode currency_code:currencyCode email
            }
        }"#;
        const WRITE: &str = r#"mutation($id: UUID!, $input: UpdateStorefrontCartContextInput!) {
            updateStorefrontCartContext(cartId:$id, input:$input) {
                cart {
                    id tenant_id:tenantId channel_id:channelId channel_slug:channelSlug
                    locale_code:localeCode currency_code:currencyCode email
                }
                context { locale default_locale:defaultLocale available_locales:availableLocales }
            }
        }"#;
        let (query, vars) = match input {
            Some(input) => (WRITE, json!({"id":self.id,"input":input})),
            None => (READ, json!({"id":self.id})),
        };
        let request =
            GraphqlRequest::new(query).variables(async_graphql::Variables::from_json(vars));
        let response = rustok_cart::with_guest_cart_request_scope(
            token.map(str::to_owned),
            self.schema.execute(request),
        )
        .await;
        serde_json::to_value(response).unwrap()
    }

    async fn success(&self, api: CartApi, input: Option<&Value>) -> Value {
        match api {
            CartApi::Rest => self.rest(input, Some(&self.token), StatusCode::OK).await,
            CartApi::Graphql => {
                let response = self.graphql(input, Some(&self.token)).await;
                let path = if input.is_some() {
                    "/updateStorefrontCartContext"
                } else {
                    "/storefrontCart"
                };
                rustok_test_utils::response::GraphqlCheck::new("storefront cart", &response)
                    .unwrap()
                    .assert_no_errors()
                    .unwrap()
                    .data_at(path)
                    .unwrap()
            }
        }
    }

    fn assert_cart(&self, cart: &Value, locale: &str, email: Option<&str>) {
        let expected = json!({
            "id":self.id, "tenant_id":self.tenant, "channel_id":self.channel_id,
            "channel_slug":"saved-shop","locale_code":locale,"currency_code":"EUR","email":email
        });
        for (key, expected) in expected.as_object().unwrap() {
            assert_eq!(cart.get(key), Some(expected), "cart field {key}");
        }
    }

    async fn assert_saved(
        &self,
        locale: &str,
        email: Option<&str>,
    ) -> chrono::DateTime<chrono::Utc> {
        let saved = self.owner.get_cart(self.tenant, self.id).await.unwrap();
        assert_eq!((saved.id, saved.tenant_id), (self.id, self.tenant));
        assert_eq!(saved.channel_id, Some(self.channel_id));
        assert_eq!(saved.channel_slug.as_deref(), Some("saved-shop"));
        assert_eq!(saved.currency_code, "EUR");
        assert_eq!(saved.locale_code.as_deref(), Some(locale));
        assert_eq!(saved.email.as_deref(), email);
        saved.updated_at
    }

    async fn patch(&self, writer: CartApi, input: Value, locale: &str, email: Option<&str>) {
        let ack = self.success(writer, Some(&input)).await;
        // Store context exposes a language tag. Cart owns a lowercase storage key.
        let key = match locale {
            CHANNEL_DEFAULT => "sr-latn-rs",
            "en" => "en",
            _ => panic!("unexpected locale in cart fixture"),
        };
        self.assert_cart(&ack["cart"], key, email);
        let context = &ack["context"];
        assert_eq!(context["locale"], locale);
        assert_eq!(context["default_locale"], CHANNEL_DEFAULT);
        assert_eq!(context["available_locales"], json!([CHANNEL_DEFAULT, "en"]));
        self.assert_saved(key, email).await;
        let observed = self.success(writer.other(), None).await;
        self.assert_cart(&observed, key, email);
    }
}

#[tokio::test]
async fn rest_and_graphql_cart_reset_use_saved_channel_not_page_language() {
    for first in [CartApi::Rest, CartApi::Graphql] {
        let fixture = cart_context_fixture().await;
        fixture.assert_saved("en", None).await;
        fixture
            .patch(first, json!({"locale":null}), CHANNEL_DEFAULT, None)
            .await;
        fixture
            .patch(first.other(), json!({"locale":"en"}), "en", None)
            .await;
        fixture
            .patch(first.other(), json!({"locale":null}), CHANNEL_DEFAULT, None)
            .await;
        fixture
            .patch(
                first.other(),
                json!({"email":BUYER}),
                CHANNEL_DEFAULT,
                Some(BUYER),
            )
            .await;
        fixture
            .patch(first, json!({"locale":"en"}), "en", Some(BUYER))
            .await;
        fixture
            .patch(first, json!({"email":null}), "en", None)
            .await;
    }
}

#[tokio::test]
async fn rest_and_graphql_cart_refuse_invalid_scope_without_partial_changes() {
    use rustok_test_utils::response::GraphqlCheck;
    let fixture = cart_context_fixture().await;
    fixture
        .patch(CartApi::Rest, json!({"email":BUYER}), "en", Some(BUYER))
        .await;
    let (_, other_token) = rustok_cart::prepare_guest_cart_metadata(None, json!({}));
    let other_token = other_token.unwrap();
    for (token, status, rest_code, gql_code) in [
        (
            None,
            StatusCode::FORBIDDEN,
            "cart.guest_access_denied",
            "CART_ACCESS_DENIED",
        ),
        (
            Some(other_token.as_str()),
            StatusCode::FORBIDDEN,
            "cart.guest_access_denied",
            "CART_ACCESS_DENIED",
        ),
        (
            Some(fixture.token.as_str()),
            StatusCode::BAD_REQUEST,
            "commerce_store_context_invalid",
            "STORE_CONTEXT_REQUEST_INVALID",
        ),
    ] {
        // Every denied write also attempts a valid email change. It must not stick.
        let locale = if status == StatusCode::FORBIDDEN {
            CHANNEL_DEFAULT
        } else {
            "ru-RU"
        };
        let input = json!({"locale":locale,"email":"changed@example.com"});
        let before = fixture.assert_saved("en", Some(BUYER)).await;
        if status == StatusCode::FORBIDDEN {
            let denied = fixture.rest(None, token, status).await;
            assert_eq!(denied["code"], rest_code);
            assert!(!denied.to_string().contains(BUYER));
            let result = fixture.graphql(None, token).await;
            let read = GraphqlCheck::new("storefrontCart", &result).unwrap();
            read.assert_error_count(1).unwrap();
            read.error_path(0, &[json!("storefrontCart")]).unwrap();
            read.error_code(0, gql_code).unwrap();
            assert_eq!(result.get("data"), Some(&Value::Null));
            assert!(!result.to_string().contains(BUYER));
        }
        let rest = fixture.rest(Some(&input), token, status).await;
        assert_eq!(rest["code"], rest_code);
        assert!(rest.get("cart").is_none() && rest.get("context").is_none());
        if status == StatusCode::FORBIDDEN {
            assert_eq!(rest["retryable"], false);
        }
        assert_eq!(fixture.assert_saved("en", Some(BUYER)).await, before);
        let gql = fixture.graphql(Some(&input), token).await;
        let check = GraphqlCheck::new("updateStorefrontCartContext", &gql).unwrap();
        check.assert_error_count(1).unwrap();
        check
            .error_path(0, &[json!("updateStorefrontCartContext")])
            .unwrap();
        check.error_code(0, gql_code).unwrap();
        assert_eq!(gql["errors"][0]["extensions"]["retryable"], false);
        assert_eq!(gql.get("data"), Some(&Value::Null));
        for response in [rest, gql] {
            let body = response.to_string();
            for hidden in [
                BUYER,
                fixture.token.as_str(),
                other_token.as_str(),
                "changed@example.com",
            ] {
                assert!(!body.contains(hidden));
            }
        }
        assert_eq!(fixture.assert_saved("en", Some(BUYER)).await, before);
    }
    fixture
        .patch(
            CartApi::Graphql,
            json!({"locale":null}),
            CHANNEL_DEFAULT,
            Some(BUYER),
        )
        .await;
}
