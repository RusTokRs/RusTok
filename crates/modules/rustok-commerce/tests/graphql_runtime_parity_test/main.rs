use async_graphql::{EmptySubscription, Request, Schema};
use rust_decimal::Decimal;
use rustok_api::Permission;
use rustok_api::{AuthContext, RequestContext, TenantContext};
use rustok_cart::CartService;
use rustok_cart::dto::{
    AddCartLineItemInput, CartLineFulfillmentRequirement, CreateCartInput, SetCartAdjustmentInput,
};
use rustok_commerce::ShippingProfileService;
use rustok_commerce::dto::{CompleteCheckoutInput, ShippingProfileTranslationInput};
use rustok_commerce::graphql::{CommerceMutation, CommerceQuery};
use rustok_customer::CustomerService;
use rustok_customer::dto::CreateCustomerInput;
use rustok_fulfillment::FulfillmentService;
use rustok_fulfillment::dto::{
    CreateFulfillmentInput, CreateShippingOptionInput, DeliverFulfillmentInput,
    ShipFulfillmentInput, ShippingOptionTranslationInput,
};
use rustok_order::OrderService;
use rustok_order::dto::{
    CreateOrderInput, CreateOrderLineItemInput, OrderLineFulfillmentRequirement,
};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_payment::PaymentRefundCreationService;
use rustok_payment::PaymentService;
use rustok_payment::dto::{
    AuthorizePaymentInput, CapturePaymentInput, CreatePaymentCollectionInput, CreateRefundInput,
};
use rustok_pricing::PricingService;
use rustok_product::CatalogService;
use rustok_product::dto::{
    CreateProductInput, CreateVariantInput, PriceInput, ProductTranslationInput,
};
use rustok_region::dto::{CreateRegionInput, RegionTranslationInput};
use rustok_region::services::RegionService;
use rustok_test_utils::{db::setup_test_db, helpers::unique_slug, mock_non_durable_event_bus};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use sea_orm_migration::{MigrationTrait, prelude::SchemaManager};
use serde_json::Value;
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

#[path = "../support/staged_checkout.rs"]
mod staged_checkout_fixture;
#[path = "../support/mod.rs"]
mod support;
use staged_checkout_fixture::StagedCheckoutFixture;

type CommerceSchema = Schema<CommerceQuery, CommerceMutation, EmptySubscription>;

const STOREFRONT_QUERY_TEMPLATE: &str = r#"
query {
  storefrontProducts(locale: "de") {
    total
    items { title handle }
  }
  storefrontProduct(locale: "de", handle: "__HANDLE__") {
    translations { locale title handle }
  }
}
"#;

async fn outbox_event_bus(db: &DatabaseConnection) -> TransactionalEventBus {
    SysEventsMigration
        .up(&SchemaManager::new(db))
        .await
        .expect("sys events migration should run");
    TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())))
}

fn catalog_fixture(db: &DatabaseConnection, event_bus: TransactionalEventBus) -> CatalogService {
    CatalogService::new(db.clone(), event_bus.clone())
        .with_pricing_port(rustok_pricing::in_process_product_pricing_port(
            Some(rustok_product::in_process_product_variant_pricing_reference_port()),
            event_bus.clone(),
            Some(rustok_pricing::PricingChannelRuntime::from(
                rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
            )),
        ))
        .with_inventory_port(rustok_inventory::in_process_product_inventory_port(
            crate::product_reference::transaction(),
            db.clone(),
            event_bus,
        ))
}

async fn ensure_channel_translation_schema(db: &DatabaseConnection) {
    // The shared fixture builds current Channel entities directly. Apply the
    // owner migration for its private translation tables with empty legacy parents.
    db.execute_unprepared(
        "ALTER TABLE channels ADD COLUMN name TEXT NOT NULL DEFAULT 'Channel';
         ALTER TABLE channel_resolution_policy_sets ADD COLUMN name TEXT NOT NULL DEFAULT 'Policy';",
    )
    .await
    .unwrap();
    rustok_channel::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261208_000014_localize_channel_names")
        .expect("Channel translation migration is registered")
        .up(&SchemaManager::new(db))
        .await
        .unwrap();
}

async fn setup() -> (DatabaseConnection, CatalogService, CartService) {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    ensure_channel_translation_schema(&db).await;
    let event_bus = outbox_event_bus(&db).await;
    (
        db.clone(),
        catalog_fixture(&db, event_bus),
        crate::support::native_cart_shipping_runtime(db.clone()).cart_service(db),
    )
}

async fn setup_checkout() -> (
    DatabaseConnection,
    CatalogService,
    CartService,
    StagedCheckoutFixture,
    FulfillmentService,
) {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    ensure_channel_translation_schema(&db).await;
    let event_bus = outbox_event_bus(&db).await;
    (
        db.clone(),
        catalog_fixture(&db, event_bus.clone()),
        crate::support::native_cart_shipping_runtime(db.clone()).cart_service(db.clone()),
        StagedCheckoutFixture::new(
            db.clone(),
            event_bus.clone(),
            Arc::new(catalog_fixture(&db, event_bus.clone())),
            rustok_inventory::in_process_inventory_checkout_ports(
                crate::product_reference::availability(&db),
                db.clone(),
                event_bus.clone(),
            ),
        ),
        FulfillmentService::new(db),
    )
}

async fn capture_payment_collection_for_refund(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    collection_id: Uuid,
    amount: Decimal,
) {
    let payment_service = PaymentService::new(db.clone());
    payment_service
        .authorize_collection(
            tenant_id,
            collection_id,
            AuthorizePaymentInput {
                provider_id: Some("manual".to_string()),
                provider_payment_id: Some(format!("test-payment-{collection_id}")),
                amount: Some(amount),
                metadata: serde_json::json!({ "source": "graphql-runtime-refund-capture" }),
            },
        )
        .await
        .expect("payment collection should be authorized before refund");
    payment_service
        .capture_collection(
            tenant_id,
            collection_id,
            CapturePaymentInput {
                amount: Some(amount),
                metadata: serde_json::json!({ "source": "graphql-runtime-refund-capture" }),
            },
        )
        .await
        .expect("payment collection should be captured before refund");
}

fn create_product_input() -> CreateProductInput {
    CreateProductInput {
        attribute_values: Default::default(),
        translations: vec![
            ProductTranslationInput {
                locale: "en".to_string(),
                title: "Parity Product".to_string(),
                description: Some("English description".to_string()),
                handle: Some(unique_slug("parity-product")),
                meta_title: None,
                meta_description: None,
            },
            ProductTranslationInput {
                locale: "de".to_string(),
                title: "Paritaet Produkt".to_string(),
                description: Some("German description".to_string()),
                handle: Some(unique_slug("paritaet-produkt")),
                meta_title: None,
                meta_description: None,
            },
        ],
        variant_axes: vec![],
        variants: vec![CreateVariantInput {
            sku: Some("PARITY-SKU-1".to_string()),
            barcode: None,
            shipping_profile_slug: None,
            axis_values: vec![],
            attribute_values: vec![],
            prices: vec![PriceInput {
                currency_code: "EUR".to_string(),
                channel_id: None,
                channel_slug: None,
                amount: Decimal::from_str("19.99").expect("valid decimal"),
                compare_at_amount: None,
            }],
            inventory_quantity: 5,
            inventory_policy: "deny".to_string(),
            weight: None,
            weight_unit: None,
        }],
        seller_id: None,
        vendor: Some("Parity Vendor".to_string()),
        product_type: Some("physical".to_string()),
        shipping_profile_slug: None,
        primary_category_id: None,
        tags: vec![],
        brands: vec![],
        publish: false,
        metadata: serde_json::json!({}),
    }
}

fn tenant_context(tenant_id: Uuid) -> TenantContext {
    TenantContext {
        id: tenant_id,
        name: "Parity Tenant".to_string(),
        slug: format!("parity-tenant-{tenant_id}"),
        domain: None,
        settings: serde_json::json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    }
}

fn request_context(tenant_id: Uuid, locale: &str) -> RequestContext {
    RequestContext {
        tenant_id,
        user_id: None,
        correlation_id: "test-correlation-id".to_string(),
        channel_id: None,
        channel_slug: None,
        channel_resolution_source: None,
        locale: locale.to_string(),
    }
}

fn request_context_with_channel(
    tenant_id: Uuid,
    locale: &str,
    channel_id: Uuid,
    channel_slug: &str,
) -> RequestContext {
    RequestContext {
        tenant_id,
        user_id: None,
        correlation_id: "test-correlation-id".to_string(),
        channel_id: Some(channel_id),
        channel_slug: Some(channel_slug.to_string()),
        channel_resolution_source: None,
        locale: locale.to_string(),
    }
}

async fn seed_active_channel_fixture(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    channel_id: Uuid,
    channel_slug: &str,
    is_active: bool,
) {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO channels (id, tenant_id, slug, is_active, is_default, settings, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        vec![
            channel_id.into(),
            tenant_id.into(),
            channel_slug.into(),
            is_active.into(),
            false.into(),
            serde_json::json!({}).to_string().into(),
        ],
    ))
    .await
    .expect("channel should be inserted");
}

async fn seed_active_price_list(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    name: &str,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
    adjustment_percent: Option<&str>,
) -> Uuid {
    seed_active_price_list_with_window(
        db,
        tenant_id,
        name,
        channel_id,
        channel_slug,
        adjustment_percent,
        None,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn seed_active_price_list_with_window(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    name: &str,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
    adjustment_percent: Option<&str>,
    starts_at: Option<chrono::DateTime<chrono::Utc>>,
    ends_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Uuid {
    let price_list_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO price_lists (id, tenant_id, type, status, channel_id, channel_slug, rule_kind, adjustment_percent, starts_at, ends_at, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        vec![
            price_list_id.into(),
            tenant_id.into(),
            "sale".into(),
            "active".into(),
            channel_id.into(),
            channel_slug
                .map(|value| value.to_ascii_lowercase())
                .into(),
            adjustment_percent
                .map(|_| "percentage_discount".to_string())
                .into(),
            adjustment_percent.map(|value| value.to_string()).into(),
            starts_at.into(),
            ends_at.into(),
        ],
    ))
    .await
    .expect("active price list should be inserted");

    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO price_list_translations (id, price_list_id, locale, name, description)
         VALUES (?, ?, ?, ?, ?)",
        vec![
            Uuid::new_v4().into(),
            price_list_id.into(),
            "en".into(),
            name.into(),
            Some(format!("GraphQL pricing helper {name}")).into(),
        ],
    ))
    .await
    .expect("price list translation should be inserted");

    price_list_id
}

async fn set_stock_location_channel_visibility(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    allowed_channel_slugs: &[&str],
) {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "UPDATE stock_locations SET metadata = ? WHERE tenant_id = ?",
        vec![
            serde_json::json!({
                "channel_visibility": {
                    "allowed_channel_slugs": allowed_channel_slugs
                }
            })
            .to_string()
            .into(),
            tenant_id.into(),
        ],
    ))
    .await
    .expect("stock location visibility should be updated");
}

fn auth_context(tenant_id: Uuid) -> AuthContext {
    AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![Permission::PRODUCTS_READ, Permission::PRODUCTS_LIST],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    }
}

fn pricing_update_auth_context(tenant_id: Uuid) -> AuthContext {
    AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![
            Permission::PRODUCTS_READ,
            Permission::PRODUCTS_LIST,
            Permission::PRODUCTS_UPDATE,
        ],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    }
}

fn admin_order_auth_context(tenant_id: Uuid) -> AuthContext {
    AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![
            Permission::ORDERS_READ,
            Permission::ORDERS_LIST,
            Permission::ORDERS_UPDATE,
            Permission::PAYMENTS_READ,
            Permission::PAYMENTS_UPDATE,
            Permission::FULFILLMENTS_READ,
            Permission::FULFILLMENTS_UPDATE,
        ],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    }
}

fn admin_fulfillment_auth_context(tenant_id: Uuid) -> AuthContext {
    AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![
            Permission::FULFILLMENTS_READ,
            Permission::FULFILLMENTS_CREATE,
            Permission::FULFILLMENTS_UPDATE,
        ],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    }
}

fn customer_auth_context(tenant_id: Uuid, user_id: Uuid) -> AuthContext {
    AuthContext {
        user_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    }
}

const FIXTURE_MODULES: [&str; 3] = ["cart", "commerce", "product"];

struct FixtureModulePolicy(DatabaseConnection);

#[async_trait::async_trait]
impl rustok_api::module_policy::ModuleEffectivePolicyReader for FixtureModulePolicy {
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

        // This fixture models only the explicit tenant choices seeded by the suite.
        let mut decisions = Vec::new();
        for module_slug in FIXTURE_MODULES {
            let enabled = rustok_api::is_tenant_module_enabled(&self.0, tenant_id, module_slug)
                .await
                .map_err(|_| ModuleEffectivePolicyReaderError::Unavailable)?;
            decisions.push(ModuleEffectivePolicyDecisionView {
                module_slug: module_slug.into(),
                enabled,
                selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                policy_revision: "fixture".into(),
                denial_reasons: Vec::new(),
            });
        }
        Ok(ModuleEffectivePolicyView {
            policy_revision: "fixture".into(),
            decisions,
        })
    }
}

fn build_schema(
    db: &DatabaseConnection,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: Option<AuthContext>,
) -> CommerceSchema {
    build_schema_with_region(
        db,
        tenant,
        request_context,
        auth,
        Some(rustok_region::in_process_region_read_port(db.clone())),
    )
}

fn build_schema_with_region(
    db: &DatabaseConnection,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: Option<AuthContext>,
    region: Option<Arc<dyn rustok_region::RegionReadPort>>,
) -> CommerceSchema {
    build_schema_with_region_and_pricing_region(
        db,
        tenant,
        request_context,
        auth,
        region.clone(),
        region,
    )
}

fn build_schema_with_region_and_pricing_region(
    db: &DatabaseConnection,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: Option<AuthContext>,
    region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    pricing_region: Option<Arc<dyn rustok_region::RegionReadPort>>,
) -> CommerceSchema {
    build_schema_with_checkout_execution(
        db,
        tenant,
        request_context,
        auth,
        region,
        pricing_region,
        Some(rustok_fulfillment::in_process_checkout_fulfillment_execution_port(db.clone())),
    )
}

fn build_schema_with_checkout_execution(
    db: &DatabaseConnection,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: Option<AuthContext>,
    region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    pricing_region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    execution: Option<Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>>,
) -> CommerceSchema {
    build_schema_with_checkout_owners(
        db,
        tenant,
        request_context,
        auth,
        region,
        pricing_region,
        execution,
        Some(
            rustok_order::in_process_checkout_order_payment_settlement_port(
                db.clone(),
                mock_non_durable_event_bus(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                )),
            ),
        ),
    )
}

fn build_schema_with_checkout_owners(
    db: &DatabaseConnection,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: Option<AuthContext>,
    region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    pricing_region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    execution: Option<Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>>,
    settlement: Option<Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>>,
) -> CommerceSchema {
    build_schema_with_checkout_projection(
        db,
        tenant,
        request_context,
        auth,
        region,
        pricing_region,
        execution,
        settlement,
        Some(
            rustok_order::in_process_checkout_order_projection_read_port(
                db.clone(),
                mock_non_durable_event_bus(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                )),
            ),
        ),
    )
}

fn build_schema_with_checkout_projection(
    db: &DatabaseConnection,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: Option<AuthContext>,
    region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    pricing_region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    execution: Option<Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>>,
    settlement: Option<Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>>,
    projection: Option<Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>>,
) -> CommerceSchema {
    build_schema_with_checkout_lifecycle(
        db,
        tenant,
        request_context,
        auth,
        region,
        pricing_region,
        execution,
        settlement,
        projection,
        Some(rustok_order::in_process_checkout_order_lifecycle_binding(
            db.clone(),
            mock_non_durable_event_bus(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        )),
    )
}

fn build_schema_with_checkout_lifecycle(
    db: &DatabaseConnection,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: Option<AuthContext>,
    region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    pricing_region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    execution: Option<Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>>,
    settlement: Option<Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>>,
    projection: Option<Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>>,
    lifecycle: Option<rustok_order_ports::CheckoutOrderLifecycleBinding>,
) -> CommerceSchema {
    build_schema_with_checkout_admission(
        db,
        tenant,
        request_context,
        auth,
        region,
        pricing_region,
        execution,
        settlement,
        projection,
        lifecycle,
        None,
    )
}

fn build_schema_with_checkout_admission(
    db: &DatabaseConnection,
    tenant: TenantContext,
    request_context: RequestContext,
    auth: Option<AuthContext>,
    region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    pricing_region: Option<Arc<dyn rustok_region::RegionReadPort>>,
    execution: Option<Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>>,
    settlement: Option<Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>>,
    projection: Option<Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>>,
    lifecycle: Option<rustok_order_ports::CheckoutOrderLifecycleBinding>,
    admission_override: Option<Option<Arc<dyn rustok_cart_ports::StorefrontCheckoutAdmissionPort>>>,
) -> CommerceSchema {
    let event_bus = mock_non_durable_event_bus();
    let cart_shipping = crate::support::native_cart_shipping_runtime(db.clone());
    // Explicit detached fixture composition. Product capabilities are no longer
    // manufactured by GraphQL merely because a host has no Product binding.
    let channel = Some(rustok_pricing::PricingChannelRuntime::from(
        rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
    ));
    let product_pricing = rustok_pricing::in_process_product_pricing_port(
        Some(rustok_product::in_process_product_variant_pricing_reference_port()),
        event_bus.clone(),
        channel.clone(),
    );
    let product_inventory = rustok_inventory::in_process_product_inventory_port(
        crate::product_reference::transaction(),
        db.clone(),
        event_bus.clone(),
    );
    let product_read = rustok_product::ProductCatalogReadRuntime::in_process_with_collaborators(
        db.clone(),
        event_bus.clone(),
        Some(product_pricing.clone()),
        Some(product_inventory.clone()),
        None,
    );
    let product_command =
        rustok_product::ProductCatalogCommandRuntime::in_process_with_collaborators(
            db.clone(),
            event_bus.clone(),
            Some(product_pricing),
            Some(product_inventory),
            None,
        )
        .with_brand_reference_port(Some(rustok_brand::in_process_brand_reference_port()))
        .unwrap()
        .with_shipping_profile_port(Arc::new(ShippingProfileService::new(db.clone())))
        .unwrap();

    let host = rustok_api::HostRuntimeContext::new(db.clone())
        .with_shared_value(rustok_payment::in_process_checkout_payment_admission_fence_port())
        .with_shared_value(rustok_cart::in_process_cart_checkout_transaction_port())
        .with_shared_value(rustok_payment::in_process_checkout_payment_execution_port(
            db.clone(),
            rustok_commerce::checkout_execution_admission_port(db.clone()),
        ))
        .with_shared_value(rustok_payment::in_process_payment_collection_port(
            db.clone(),
        ))
        .with_shared_value(
            rustok_payment::in_process_payment_admin_collection_command_port(
                db.clone(),
                rustok_payment::providers::PaymentProviderRegistry::with_manual_provider(),
                rustok_commerce::checkout_execution_admission_port(db.clone()),
            ),
        )
        .with_shared_value(
            rustok_payment::in_process_payment_admin_refund_command_port(
                db.clone(),
                rustok_payment::providers::PaymentProviderRegistry::with_manual_provider(),
            ),
        )
        .with_shared_value(rustok_payment::in_process_payment_admin_read_port(
            db.clone(),
        ))
        .with_shared_value(rustok_payment::in_process_payment_order_read_port(
            db.clone(),
        ))
        .with_shared_value(rustok_payment::in_process_payment_cart_read_port(
            db.clone(),
        ))
        .with_shared_value(
            rustok_commerce::graphql_runtime::CommerceOrderReadRuntime::new(
                rustok_order::in_process_order_read_port(db.clone(), event_bus.clone()),
            ),
        )
        .with_shared_value(
            rustok_order::in_process_order_admin_command_port_with_runtime(
                db.clone(),
                event_bus.clone(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                )),
            ),
        )
        .with_shared_value(rustok_order::in_process_order_post_order_command_port(
            db.clone(),
            event_bus.clone(),
        ))
        .with_shared_value(
            rustok_order::in_process_order_cancellation_transaction_port(
                db.clone(),
                event_bus.clone(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                )),
            ),
        )
        // Detached fixtures explicitly opt out of physical stock movement.
        .with_shared_value(Some(
            rustok_fulfillment::in_process_fulfillment_admin_command_port_with_shipment_stock(
                db.clone(),
                rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider(),
                std::sync::Arc::new(rustok_fulfillment::NoopShipmentStockPort),
            ),
        ))
        .with_shared_value(Some(
            rustok_fulfillment::in_process_fulfillment_admin_create_command_port(
                db.clone(),
                rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider(),
            ),
        ))
        .with_shared_value(execution)
        .with_shared_value(settlement)
        .with_shared_value(projection)
        .with_shared_value(lifecycle)
        .with_shared_value(Some(rustok_fulfillment_ports::ShippingOptionReadBinding {
            storefront: rustok_fulfillment::in_process_shipping_option_read_port(db.clone()),
            admin: rustok_fulfillment::in_process_shipping_option_admin_read_port(db.clone()),
        }))
        .with_shared_value(Some(
            rustok_fulfillment::in_process_shipping_option_admin_command_port(db.clone()),
        ))
        .with_shared_value(Some(rustok_fulfillment::in_process_fulfillment_read_port(
            db.clone(),
        )))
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
        .with_shared_value(Some(
            rustok_test_utils::locale_policy::fixture_channel_locale_read_policy(),
        ))
        .with_shared_value(Some(cart_shipping.promotion_port(db.clone())))
        .with_shared_value(Some(product_read.read_port()))
        .with_shared_value(Some(product_read.storefront_detail_read_port()))
        .with_shared_value(product_read.schema_read_port())
        .with_shared_value(product_read.structural_reference_port())
        .with_shared_value(Some(rustok_pricing::in_process_pricing_write_port(
            db.clone(),
            event_bus.clone(),
            product_read.clone(),
            channel.clone(),
        )))
        .with_shared_value(Some(product_command.command_port()))
        .with_shared_value(product_command.schema_write_port())
        .with_shared_value(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        ))
        .with_shared_value(rustok_pricing::in_process_pricing_read_port(
            db.clone(),
            event_bus.clone(),
            product_read,
            Some(rustok_pricing::PricingChannelRuntime::from(
                rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
            )),
            pricing_region,
        ))
        .with_shared_value(cart_shipping.storefront_port(db.clone()))
        .with_shared_value(
            admission_override.unwrap_or_else(|| {
                Some(cart_shipping.storefront_checkout_admission_port(db.clone()))
            }),
        )
        .with_shared_value(rustok_customer::in_process_customer_read_port(db.clone()))
        .with_shared_value(rustok_inventory::in_process_inventory_checkout_ports(
            crate::product_reference::availability(&db.clone()),
            db.clone(),
            event_bus.clone(),
        ))
        .with_shared_value(
            rustok_api::module_policy::SharedModuleEffectivePolicyReader(Arc::new(
                FixtureModulePolicy(db.clone()),
            )),
        )
        .with_shared_value(rustok_channel::ports::in_process_active_selection_port(
            db.clone(),
        ));
    let host = host
        .with_shared_value(rustok_region::in_process_region_read_port(db.clone()))
        .with_shared_value(region);
    let mut builder = Schema::build(
        CommerceQuery,
        CommerceMutation::default(),
        EmptySubscription,
    )
    .data(db.clone())
    .data(event_bus)
    .data(rustok_api::graphql::GraphqlRuntimeInputs::new(host))
    .data(tenant)
    .data(request_context);

    if let Some(auth) = auth {
        builder = builder.data(auth);
    }

    builder.finish()
}

fn storefront_query(handle: &str) -> String {
    STOREFRONT_QUERY_TEMPLATE.replace("__HANDLE__", handle)
}

fn admin_query(tenant_id: Uuid, product_id: Uuid) -> String {
    format!(
        r#"
        query {{
          products(tenantId: "{tenant_id}", locale: "en", filter: {{ page: 1, perPage: 20 }}) {{
            total
            items {{ title handle }}
          }}
          product(tenantId: "{tenant_id}", id: "{product_id}", locale: "en") {{
            translations {{ locale title handle }}
          }}
        }}
        "#
    )
}

fn admin_order_mutation(
    tenant_id: Uuid,
    actor_id: Uuid,
    order_id: Uuid,
    payment_collection_id: Uuid,
    fulfillment_id: Uuid,
) -> String {
    format!(
        r#"
        mutation {{
          authorizePaymentCollection(
            tenantId: "{tenant_id}",
            id: "{payment_collection_id}",
            input: {{
              providerId: "manual"
              providerPaymentId: "graphql-pay-1"
              amount: "25.00"
              metadata: "{{\"source\":\"graphql-admin-order-parity\",\"step\":\"authorize\"}}"
            }}
          ) {{
            status
            authorizedAmount
          }}
          capturePaymentCollection(
            tenantId: "{tenant_id}",
            id: "{payment_collection_id}",
            input: {{
              amount: "25.00"
              metadata: "{{\"source\":\"graphql-admin-order-parity\",\"step\":\"capture\"}}"
            }}
          ) {{
            status
            capturedAmount
          }}
          markOrderPaid(
            tenantId: "{tenant_id}",
            userId: "{actor_id}",
            id: "{order_id}",
            input: {{
              paymentId: "graphql-pay-1"
              paymentMethod: "manual"
            }}
          ) {{
            status
            paymentId
            paymentMethod
          }}
          shipFulfillment(
            idempotencyKey: "graphql-fulfillment:{fulfillment_id}:ship",
            tenantId: "{tenant_id}",
            id: "{fulfillment_id}",
            input: {{
              carrier: "manual"
              trackingNumber: "TRACK-789"
              metadata: "{{\"source\":\"graphql-admin-order-parity\",\"step\":\"ship-fulfillment\"}}"
            }}
          ) {{
            status
            trackingNumber
          }}
          deliverFulfillment(
            idempotencyKey: "graphql-fulfillment:{fulfillment_id}:deliver",
            tenantId: "{tenant_id}",
            id: "{fulfillment_id}",
            input: {{
              deliveredNote: "Left at reception"
              metadata: "{{\"source\":\"graphql-admin-order-parity\",\"step\":\"deliver-fulfillment\"}}"
            }}
          ) {{
            status
            deliveredNote
          }}
        }}
        "#
    )
}

fn admin_order_parity_query(
    tenant_id: Uuid,
    order_id: Uuid,
    payment_collection_id: Uuid,
    fulfillment_id: Uuid,
) -> String {
    format!(
        r#"
        query {{
          order(tenantId: "{tenant_id}", id: "{order_id}") {{
            order {{
              id
              status
              totalAmount
              taxTotal
              taxIncluded
              taxLines {{
                providerId
              }}
              paymentId
              paymentMethod
              trackingNumber
              carrier
              deliveredSignature
            }}
            paymentCollection {{
              id
              status
              authorizedAmount
              capturedAmount
            }}
            fulfillment {{
              id
              status
              trackingNumber
              deliveredNote
            }}
          }}
          orders(tenantId: "{tenant_id}", filter: {{ page: 1, perPage: 20, status: "delivered" }}) {{
            total
            items {{
              id
              status
              totalAmount
              taxTotal
              taxIncluded
              taxLines {{
                providerId
              }}
              trackingNumber
              deliveredSignature
            }}
          }}
          paymentCollection(tenantId: "{tenant_id}", id: "{payment_collection_id}") {{
            id
            status
            providerId
            authorizedAmount
            capturedAmount
            payments {{
              providerPaymentId
              status
              capturedAmount
            }}
          }}
          fulfillment(tenantId: "{tenant_id}", id: "{fulfillment_id}") {{
            id
            status
            trackingNumber
            deliveredNote
          }}
          paymentCollections(
            tenantId: "{tenant_id}",
            filter: {{ page: 1, perPage: 20, orderId: "{order_id}", status: "captured" }}
          ) {{
            total
            items {{
              id
              status
              orderId
            }}
          }}
          fulfillments(
            tenantId: "{tenant_id}",
            filter: {{ page: 1, perPage: 20, orderId: "{order_id}", status: "delivered" }}
          ) {{
            total
            items {{
              id
              status
              orderId
              trackingNumber
            }}
          }}
        }}
        "#
    )
}

fn admin_create_refund_mutation(
    tenant_id: Uuid,
    payment_collection_id: Uuid,
    amount: &str,
    reason: &str,
    step: &str,
) -> String {
    format!(
        r#"
        mutation {{
          createRefund(
            tenantId: "{tenant_id}",
            paymentCollectionId: "{payment_collection_id}",
            idempotencyKey: "graphql-refund-{step}",
            input: {{
              amount: "{amount}"
              reason: "{reason}"
              metadata: "{{\"source\":\"graphql-refund\",\"step\":\"{step}\"}}"
            }}
          ) {{
            id
            status
            amount
          }}
        }}
        "#
    )
}

fn admin_complete_refund_mutation(tenant_id: Uuid, refund_id: Uuid) -> String {
    format!(
        r#"
        mutation {{
          completeRefund(
            tenantId: "{tenant_id}",
            id: "{refund_id}",
            input: {{
              metadata: "{{\"source\":\"graphql-refund\",\"step\":\"complete-1\"}}"
            }}
          ) {{
            id
            status
            refundedAt
          }}
        }}
        "#
    )
}

fn admin_cancel_refund_mutation(tenant_id: Uuid, refund_id: Uuid) -> String {
    format!(
        r#"
        mutation {{
          cancelRefund(
            tenantId: "{tenant_id}",
            id: "{refund_id}",
            input: {{
              reason: "review-failed"
              metadata: "{{\"source\":\"graphql-refund\",\"step\":\"cancel-2\"}}"
            }}
          ) {{
            id
            status
            cancelledAt
            reason
          }}
        }}
        "#
    )
}

fn admin_refund_query(tenant_id: Uuid, refund_id: Uuid, payment_collection_id: Uuid) -> String {
    format!(
        r#"
        query {{
          refund(tenantId: "{tenant_id}", id: "{refund_id}") {{
            id
            status
            amount
            reason
          }}
          refunds(
            tenantId: "{tenant_id}",
            filter: {{ page: 1, perPage: 20, paymentCollectionId: "{payment_collection_id}" }}
          ) {{
            total
            items {{
              id
              status
              paymentCollectionId
            }}
          }}
          paymentCollection(tenantId: "{tenant_id}", id: "{payment_collection_id}") {{
            id
            status
            refundedAmount
            refunds {{
              id
              status
            }}
          }}
        }}
        "#
    )
}

fn admin_refunds_list_query(tenant_id: Uuid, payment_collection_id: Uuid) -> String {
    format!(
        r#"
        query {{
          refunds(
            tenantId: "{tenant_id}",
            filter: {{ page: 1, perPage: 20, paymentCollectionId: "{payment_collection_id}" }}
          ) {{
            total
            items {{
              id
              status
              paymentCollectionId
            }}
          }}
        }}
        "#
    )
}

fn admin_refunds_list_query_with_status(
    tenant_id: Uuid,
    payment_collection_id: Uuid,
    status: &str,
) -> String {
    format!(
        r#"
        query {{
          refunds(
            tenantId: "{tenant_id}",
            filter: {{
              page: 1,
              perPage: 20,
              paymentCollectionId: "{payment_collection_id}",
              status: "{status}"
            }}
          ) {{
            total
            items {{
              id
              status
              paymentCollectionId
            }}
          }}
        }}
        "#
    )
}

fn admin_refunds_list_query_with_order(tenant_id: Uuid, order_id: Uuid) -> String {
    format!(
        r#"
        query {{
          refunds(
            tenantId: "{tenant_id}",
            filter: {{
              page: 1,
              perPage: 20,
              orderId: "{order_id}"
            }}
          ) {{
            total
            items {{
              id
              status
              paymentCollectionId
            }}
          }}
        }}
        "#
    )
}

fn storefront_refunds_query(tenant_id: Uuid, order_id: Uuid) -> String {
    format!(
        r#"
        query {{
          storefrontRefunds(
            tenantId: "{tenant_id}",
            orderId: "{order_id}",
            filter: {{ page: 1, perPage: 20 }}
          ) {{
            total
            items {{
              id
              status
              paymentCollectionId
              amount
            }}
          }}
        }}
        "#
    )
}

fn storefront_refunds_query_with_paging(
    tenant_id: Uuid,
    order_id: Uuid,
    page: u64,
    per_page: u64,
) -> String {
    format!(
        r#"
        query {{
          storefrontRefunds(
            tenantId: "{tenant_id}",
            orderId: "{order_id}",
            filter: {{ page: {page}, perPage: {per_page} }}
          ) {{
            total
            page
            perPage
            items {{
              id
            }}
          }}
        }}
        "#
    )
}

fn storefront_refunds_query_with_status(tenant_id: Uuid, order_id: Uuid, status: &str) -> String {
    format!(
        r#"
        query {{
          storefrontRefunds(
            tenantId: "{tenant_id}",
            orderId: "{order_id}",
            filter: {{ page: 1, perPage: 20, status: "{status}" }}
          ) {{
            total
            items {{ id status }}
          }}
        }}
        "#
    )
}

fn admin_return_claim_decision_mutation(
    tenant_id: Uuid,
    order_id: Uuid,
    line_item_id: Uuid,
) -> String {
    format!(
        r#"
        mutation {{
          createOrderReturnDecision(
            tenantId: "{tenant_id}"
            orderId: "{order_id}"
            input: {{
              returnRequest: {{
                reason: "damaged"
                note: "claim reviewed through GraphQL"
                items: [{{
                  lineItemId: "{line_item_id}"
                  quantity: 1
                  reason: "damaged"
                  metadata: "{{\"source\":\"graphql-return-claim-decision\",\"scope\":\"item\"}}"
                }}]
                metadata: "{{\"source\":\"graphql-return-claim-decision\",\"scope\":\"return\"}}"
              }}
              decision: {{
                action: "claim"
                claim: {{
                  description: "Operator claim review"
                  preview: "{{\"claim_type\":\"damaged_item\",\"resolution\":\"review\"}}"
                  metadata: "{{\"operator\":\"claims-desk\"}}"
                }}
                metadata: "{{\"flow\":\"claim\"}}"
              }}
            }}
          ) {{
            action
            metadata
            orderReturn {{
              id
              orderId
              status
              resolutionType
              orderChangeId
              metadata
            }}
            orderChange {{
              id
              orderId
              changeType
              description
              preview
              metadata
            }}
            refund {{ id }}
          }}
        }}
        "#
    )
}

fn admin_complete_order_return_with_exchange_mutation(
    tenant_id: Uuid,
    return_id: Uuid,
    preview_json: &str,
) -> String {
    format!(
        r#"
        mutation {{
          completeOrderReturn(
            tenantId: "{tenant_id}"
            id: "{return_id}"
            input: {{
              resolutionType: "exchange"
              exchange: {{
                description: "GraphQL exchange completion"
                preview: "{preview_json}"
                metadata: "{{\"operator\":\"exchange-desk\"}}"
              }}
              metadata: "{{\"source\":\"graphql-complete-exchange\"}}"
            }}
          ) {{
            id
            status
            resolutionType
            orderChangeId
            metadata
          }}
        }}
        "#,
        preview_json = preview_json.replace("\"", "\\\"")
    )
}

fn admin_complete_order_return_with_claim_mutation(
    tenant_id: Uuid,
    return_id: Uuid,
    preview_json: &str,
) -> String {
    format!(
        r#"
        mutation {{
          completeOrderReturn(
            tenantId: "{tenant_id}"
            id: "{return_id}"
            input: {{
              resolutionType: "claim"
              claim: {{
                description: "GraphQL claim completion"
                preview: "{preview_json}"
                metadata: "{{\"operator\":\"claim-desk\"}}"
              }}
              metadata: "{{\"source\":\"graphql-complete-claim\"}}"
            }}
          ) {{
            id
            status
            resolutionType
            orderChangeId
            metadata
          }}
        }}
        "#,
        preview_json = preview_json.replace("\"", "\\\"")
    )
}

fn admin_create_fulfillment_mutation(
    tenant_id: Uuid,
    order_id: Uuid,
    order_line_item_id: Uuid,
) -> String {
    format!(
        r#"
        mutation {{
          createFulfillment(
            tenantId: "{tenant_id}",
            input: {{
              orderId: "{order_id}"
              shippingOptionId: null
              customerId: null
              carrier: null
              trackingNumber: null
              items: [{{
                orderLineItemId: "{order_line_item_id}"
                quantity: 2
                metadata: "{{\"source\":\"graphql-manual-fulfillment\"}}"
              }}]
              metadata: "{{\"source\":\"graphql-manual-fulfillment\"}}"
            }}
          ) {{
            id
            orderId
            customerId
            status
            items {{
              orderLineItemId
              quantity
            }}
            metadata
          }}
        }}
        "#
    )
}

fn admin_partial_fulfillment_progress_mutation(
    tenant_id: Uuid,
    fulfillment_id: Uuid,
    fulfillment_item_id: Uuid,
) -> String {
    format!(
        r#"
        mutation {{
          shipFulfillment(
            idempotencyKey: "graphql-fulfillment:{fulfillment_id}:ship",
            tenantId: "{tenant_id}",
            id: "{fulfillment_id}",
            input: {{
              carrier: "manual"
              trackingNumber: "GRAPHQL-PARTIAL"
              items: [{{
                fulfillmentItemId: "{fulfillment_item_id}"
                quantity: 2
              }}]
              metadata: "{{\"source\":\"graphql-partial-ship\"}}"
            }}
          ) {{
            status
            items {{
              id
              quantity
              shippedQuantity
              deliveredQuantity
            }}
          }}
          deliverFulfillment(
            idempotencyKey: "graphql-fulfillment:{fulfillment_id}:deliver",
            tenantId: "{tenant_id}",
            id: "{fulfillment_id}",
            input: {{
              deliveredNote: "partial"
              items: [{{
                fulfillmentItemId: "{fulfillment_item_id}"
                quantity: 1
              }}]
              metadata: "{{\"source\":\"graphql-partial-deliver\"}}"
            }}
          ) {{
            status
            items {{
              id
              quantity
              shippedQuantity
              deliveredQuantity
            }}
            metadata
          }}
        }}
        "#
    )
}

fn admin_reopen_fulfillment_mutation(
    tenant_id: Uuid,
    fulfillment_id: Uuid,
    fulfillment_item_id: Uuid,
) -> String {
    format!(
        r#"
        mutation {{
          reopenFulfillment(
            idempotencyKey: "graphql-fulfillment:{fulfillment_id}:reopen",
            tenantId: "{tenant_id}",
            id: "{fulfillment_id}",
            input: {{
              items: [{{
                fulfillmentItemId: "{fulfillment_item_id}"
                quantity: 1
              }}]
              metadata: "{{\"source\":\"graphql-reopen\"}}"
            }}
          ) {{
            status
            deliveredNote
            items {{
              id
              quantity
              shippedQuantity
              deliveredQuantity
            }}
            metadata
          }}
        }}
        "#
    )
}

fn admin_reship_fulfillment_mutation(
    tenant_id: Uuid,
    fulfillment_id: Uuid,
    fulfillment_item_id: Uuid,
) -> String {
    format!(
        r#"
        mutation {{
          reshipFulfillment(
            idempotencyKey: "graphql-fulfillment:{fulfillment_id}:reship",
            tenantId: "{tenant_id}",
            id: "{fulfillment_id}",
            input: {{
              carrier: "manual"
              trackingNumber: "GRAPHQL-RESHIP"
              items: [{{
                fulfillmentItemId: "{fulfillment_item_id}"
                quantity: 2
              }}]
              metadata: "{{\"source\":\"graphql-reship\"}}"
            }}
          ) {{
            status
            trackingNumber
            deliveredNote
            items {{
              id
              quantity
              shippedQuantity
              deliveredQuantity
            }}
            metadata
          }}
        }}
        "#
    )
}

fn storefront_customer_order_query(tenant_id: Uuid, order_id: Uuid) -> String {
    format!(
        r#"
        query {{
          storefrontMe(tenantId: "{tenant_id}") {{
            id
            email
            locale
          }}
          storefrontOrder(tenantId: "{tenant_id}", id: "{order_id}") {{
            id
            customerId
            status
            currencyCode
            taxTotal
            taxIncluded
            taxLines {{
              providerId
              lineItemId
              shippingOptionId
            }}
            totalAmount
            lineItems {{
              title
              quantity
              currencyCode
            }}
          }}
        }}
        "#
    )
}

fn storefront_checkout_mutation(tenant_id: Uuid, cart_id: Uuid) -> String {
    let idempotency_key = Uuid::new_v4();
    format!(
        r#"
        mutation {{
          createStorefrontPaymentCollection(
            tenantId: "{tenant_id}",
            input: {{
              cartId: "{cart_id}"
              metadata: "{{\"source\":\"storefront-graphql-checkout\",\"step\":\"payment\"}}"
            }}
          ) {{
            id
            status
            amount
          }}
          completeStorefrontCheckout(
            tenantId: "{tenant_id}",
            idempotencyKey: "{idempotency_key}",
            input: {{
              cartId: "{cart_id}"
              createFulfillment: true
              metadata: "{{\"source\":\"storefront-graphql-checkout\",\"step\":\"complete\"}}"
            }}
          ) {{
            cart {{
              id
              status
              selectedShippingOptionId
              deliveryGroups {{
                shippingProfileSlug
                selectedShippingOptionId
                lineItemIds
              }}
            }}
            order {{ id status }}
            paymentCollection {{ id status cartId orderId }}
            fulfillment {{ id status }}
            fulfillments {{ id status shippingOptionId }}
            context {{ locale currencyCode }}
          }}
        }}
        "#
    )
}

fn storefront_cart_flow_mutation(tenant_id: Uuid) -> String {
    format!(
        r#"
        mutation {{
          createStorefrontCart(
            tenantId: "{tenant_id}",
            input: {{
              email: "guest-cart@example.com"
              currencyCode: "eur"
              countryCode: "de"
              locale: "de"
              metadata: "{{\"source\":\"storefront-graphql-cart\",\"step\":\"create\"}}"
            }}
          ) {{
            cart {{ id status currencyCode email }}
            context {{ locale currencyCode }}
          }}
        }}
        "#,
    )
}

fn storefront_cart_add_line_item_mutation(
    tenant_id: Uuid,
    cart_id: Uuid,
    variant_id: Uuid,
    expected_product_id: Option<Uuid>,
) -> String {
    let expected_product = expected_product_id
        .map(|id| format!(r#"expectedProductId: "{id}""#))
        .unwrap_or_default();
    format!(
        r#"
        mutation {{
          addStorefrontCartLineItem(
            tenantId: "{tenant_id}",
            cartId: "{cart_id}",
            input: {{
              variantId: "{variant_id}"
              {expected_product}
              quantity: 2
              metadata: "{{\"source\":\"storefront-graphql-cart\",\"step\":\"add\"}}"
            }}
          ) {{
            id
            status
            totalAmount
            lineItems {{ id title quantity totalPrice currencyCode }}
          }}
        }}
        "#
    )
}

fn storefront_cart_update_line_item_mutation(
    tenant_id: Uuid,
    cart_id: Uuid,
    line_id: Uuid,
) -> String {
    format!(
        r#"
        mutation {{
          updateStorefrontCartLineItem(
            tenantId: "{tenant_id}",
            cartId: "{cart_id}",
            lineId: "{line_id}",
            input: {{ quantity: 3 }}
          ) {{
            id
            totalAmount
            lineItems {{ id quantity totalPrice }}
          }}
        }}
        "#
    )
}

fn storefront_cart_remove_line_item_mutation(
    tenant_id: Uuid,
    cart_id: Uuid,
    line_id: Uuid,
) -> String {
    format!(
        r#"
        mutation {{
          removeStorefrontCartLineItem(
            tenantId: "{tenant_id}",
            cartId: "{cart_id}",
            lineId: "{line_id}"
          ) {{
            id
            totalAmount
            lineItems {{ id }}
          }}
        }}
        "#
    )
}

fn storefront_cart_query(tenant_id: Uuid, cart_id: Uuid) -> String {
    format!(
        r#"
        query {{
          storefrontCart(tenantId: "{tenant_id}", id: "{cart_id}") {{
            id
            email
            status
            currencyCode
            totalAmount
            lineItems {{ id title quantity totalPrice currencyCode }}
          }}
        }}
        "#
    )
}

fn storefront_cart_context_update_mutation(
    tenant_id: Uuid,
    cart_id: Uuid,
    region_id: Uuid,
    _shipping_option_id: Uuid,
) -> String {
    format!(
        r#"
        mutation {{
          updateStorefrontCartContext(
            tenantId: "{tenant_id}",
            cartId: "{cart_id}",
            input: {{
              email: null
              regionId: "{region_id}"
              selectedShippingOptionId: null
            }}
          ) {{
            cart {{
              id
              email
              regionId
              countryCode
              localeCode
              selectedShippingOptionId
            }}
            context {{
              locale
              currencyCode
              region {{ id }}
            }}
          }}
        }}
        "#
    )
}

fn storefront_discovery_query(tenant_id: Uuid, cart_id: Uuid) -> String {
    format!(
        r#"
        query {{
          storefrontRegions(tenantId: "{tenant_id}") {{
            id
            name
            currencyCode
          }}
          storefrontShippingOptions(
            tenantId: "{tenant_id}",
            filter: {{
              cartId: "{cart_id}"
              currencyCode: "usd"
            }}
          ) {{
            id
            name
            currencyCode
            amount
          }}
        }}
        "#
    )
}

async fn seed_tenant_context(db: &DatabaseConnection, tenant_id: Uuid) {
    rustok_test_host::insert_project(
        db,
        tenant_id,
        "Parity Tenant",
        &format!("parity-tenant-{tenant_id}"),
        "en",
        None,
    )
    .await
    .unwrap();

    for (locale, name, native_name, is_default) in [
        ("en", "English", "English", true),
        ("de", "German", "Deutsch", false),
    ] {
        rustok_test_host::insert_language(db, tenant_id, locale, name, native_name, is_default)
            .await
            .unwrap();
    }

    for module_slug in FIXTURE_MODULES {
        rustok_test_host::enable_module(db, tenant_id, module_slug, serde_json::json!({}))
            .await
            .unwrap();
    }
}

pub mod cart;
pub mod catalog;
pub mod checkout;
pub mod pricing;
pub mod shipping;

#[path = "../support/product_reference.rs"]
pub mod product_reference;
