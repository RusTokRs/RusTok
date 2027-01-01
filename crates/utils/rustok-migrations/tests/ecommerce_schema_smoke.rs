use rustok_migrations::SqliteTestMigrator;

use rust_decimal::Decimal;
use rustok_cart::dto::{AddCartLineItemInput, CartLineFulfillmentRequirement, CreateCartInput};
use rustok_cart::services::CartService;
use rustok_commerce::dto::ResolveStoreContextInput;
use rustok_commerce::services::StoreContextService;
use rustok_customer::dto::{CreateCustomerInput, UpdateCustomerInput};
use rustok_customer::services::CustomerService;
use rustok_fulfillment::dto::{
    CreateFulfillmentInput, CreateShippingOptionInput, DeliverFulfillmentInput,
    ShipFulfillmentInput, ShippingOptionTranslationInput,
};
use rustok_fulfillment::services::FulfillmentService;
use rustok_inventory::InventoryService;
use rustok_inventory::entities;
use rustok_order::dto::{
    CreateOrderInput, CreateOrderLineItemInput, OrderLineFulfillmentRequirement,
};
use rustok_order::services::OrderService;
use rustok_payment::dto::{
    AuthorizePaymentInput, CapturePaymentInput, CompleteRefundInput, CreatePaymentCollectionInput,
    CreateRefundInput,
};
use rustok_payment::services::{PaymentRefundCreationService, PaymentService};
use rustok_pricing::PricingService;
use rustok_product::CatalogService;
use rustok_product::dto::{
    CreateProductInput, CreateVariantInput, PriceInput, ProductTranslationInput,
};
use rustok_region::dto::{CreateRegionInput, RegionTranslationInput};
use rustok_region::services::RegionService;
use rustok_test_utils::{db::setup_test_db_with_migrations, mock_non_durable_event_bus};
use sea_orm_migration::sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait, PaginatorTrait,
    QueryFilter, Statement,
};
use std::collections::BTreeSet;
use std::str::FromStr;
use uuid::Uuid;

fn selected_order_service(db: DatabaseConnection) -> OrderService {
    let runtime = rustok_order::OrderServiceRuntime::new(
        Some(flex::in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([("order", "order")])
                .expect("static Order donor definition"),
        )),
        Some(rustok_test_utils::locale_policy::fixture_tenant_locale_policy()),
    );
    runtime.service(db, mock_non_durable_event_bus())
}

async fn load_sqlite_tables(db: &DatabaseConnection) -> BTreeSet<String> {
    db.query_all_raw(Statement::from_string(
        DatabaseBackend::Sqlite,
        "SELECT name FROM sqlite_master WHERE type = 'table'".to_string(),
    ))
    .await
    .expect("failed to query sqlite_master")
    .into_iter()
    .map(|row| {
        row.try_get::<String>("", "name")
            .expect("sqlite_master row must expose table name")
    })
    .collect()
}

#[tokio::test]
async fn pricing_service_supports_decimal_prices_on_migrated_schema() {
    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let event_bus = mock_non_durable_event_bus();
    let catalog = CatalogService::new(db.clone(), event_bus.clone());
    let product =
        rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), event_bus.clone());
    let pricing =
        PricingService::new_with_product_catalog_read_runtime(db.clone(), event_bus, product)
            .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
                rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
            )));
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;

    let product = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("catalog create_product should work before pricing smoke");
    let variant_id = product.variants[0].id;
    pricing
        .set_price(
            tenant_id,
            actor_id,
            variant_id,
            "EUR",
            decimal("89.99"),
            Some(decimal("109.99")),
        )
        .await
        .expect("pricing service should write decimal price on migrated schema");

    assert_eq!(
        pricing
            .get_price(tenant_id, variant_id, "EUR")
            .await
            .expect("pricing service should read decimal price"),
        Some(decimal("89.99"))
    );
}

#[tokio::test]
async fn region_and_store_context_services_resolve_currency_and_locales_on_migrated_schema() {
    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let region_service = RegionService::new(db.clone());
    let context_service = StoreContextService::new(
        rustok_tenant::ports::storefront_languages(
            rustok_tenant::in_process_tenant_storefront_binding(db.clone()),
        ),
        std::sync::Arc::new(RegionService::new(db.clone())),
    );
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    seed_tenant_locale(&db, tenant_id, "en", true).await;
    seed_tenant_locale(&db, tenant_id, "de", false).await;

    let region = region_service
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "Europe".to_string(),
                }],
                currency_code: "eur".to_string(),
                tax_provider_id: None,
                tax_rate: decimal("20.00"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string(), "fr".to_string()],
                metadata: serde_json::json!({"source": "migration-smoke"}),
            },
        )
        .await
        .expect("region service should create region");

    let context = context_service
        .resolve_context(
            tenant_id,
            ResolveStoreContextInput {
                region_id: Some(region.id),
                country_code: None,
                locale: Some("de".to_string()),
                currency_code: None,
            },
        )
        .await
        .expect("store context should resolve");

    assert_eq!(context.locale, "de");
    assert_eq!(context.currency_code.as_deref(), Some("EUR"));
    assert_eq!(context.region.as_ref().map(|item| item.id), Some(region.id));
}

#[tokio::test]
async fn cart_service_supports_cart_lifecycle_on_migrated_schema() {
    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let service = CartService::new(db).with_locale_policy(Some(
        rustok_test_utils::locale_policy::fixture_tenant_locale_policy(),
    ));
    let tenant_id = Uuid::new_v4();

    let cart = service
        .create_cart(tenant_id, create_cart_input())
        .await
        .expect("cart service should create cart");
    let cart = service
        .add_line_item(tenant_id, cart.id, create_cart_line_item_input())
        .await
        .expect("cart service should add line item");
    assert_eq!(cart.status, "active");
    assert_eq!(cart.line_items.len(), 1);
    assert_eq!(cart.total_amount, decimal("31.00"));

    assert_eq!(
        service
            .complete_cart(tenant_id, cart.id)
            .await
            .expect("cart service should complete cart")
            .status,
        "completed"
    );
}

#[tokio::test]
async fn customer_service_supports_storefront_customer_boundary_on_migrated_schema() {
    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let service = CustomerService::new(db);
    let tenant_id = Uuid::new_v4();

    let created = service
        .create_customer(tenant_id, create_customer_input())
        .await
        .expect("customer service should create customer");
    let fetched = service
        .get_customer_by_user(tenant_id, created.user_id.expect("user id"))
        .await
        .expect("customer service should resolve customer by user");
    assert_eq!(fetched.id, created.id);

    let updated = service
        .update_customer(
            tenant_id,
            created.id,
            UpdateCustomerInput {
                email: Some("migration-updated@example.com".to_string()),
                first_name: Some("Updated".to_string()),
                last_name: Some("Customer".to_string()),
                phone: Some("+9988776655".to_string()),
                locale: Some("ru".to_string()),
                metadata: Some(serde_json::json!({"source": "migration-smoke-updated"})),
            },
        )
        .await
        .expect("customer service should update customer");
    assert_eq!(updated.email, "migration-updated@example.com");
    assert_eq!(updated.locale.as_deref(), Some("ru"));
}

#[tokio::test]
async fn payment_services_support_collection_and_idempotent_refund_on_migrated_schema() {
    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let payment = PaymentService::new(db.clone());
    let refund_creation = PaymentRefundCreationService::new(db);
    let tenant_id = Uuid::new_v4();

    let collection = payment
        .create_collection(tenant_id, create_payment_collection_input())
        .await
        .expect("payment service should create collection");
    let authorized = payment
        .authorize_collection(
            tenant_id,
            collection.id,
            AuthorizePaymentInput {
                provider_id: None,
                provider_payment_id: None,
                amount: None,
                metadata: serde_json::json!({"step": "authorized"}),
            },
        )
        .await
        .expect("payment service should authorize collection");
    assert_eq!(authorized.status, "authorized");

    let captured = payment
        .capture_collection(
            tenant_id,
            collection.id,
            CapturePaymentInput {
                amount: Some(decimal("59.99")),
                metadata: serde_json::json!({"step": "captured"}),
            },
        )
        .await
        .expect("payment service should capture collection");
    assert_eq!(captured.status, "captured");

    let refund_input = CreateRefundInput {
        amount: decimal("10.00"),
        reason: Some("migration-smoke".to_string()),
        metadata: serde_json::json!({"step": "refund-created"}),
    };
    let refund = refund_creation
        .create_or_replay(
            tenant_id,
            collection.id,
            "ecommerce-schema-smoke:refund",
            refund_input.clone(),
        )
        .await
        .expect("refund owner should create refund");
    let replay = refund_creation
        .create_or_replay(
            tenant_id,
            collection.id,
            "ecommerce-schema-smoke:refund",
            refund_input,
        )
        .await
        .expect("refund owner should replay refund");
    assert_eq!(refund.id, replay.id);

    assert_eq!(
        payment
            .complete_refund(
                tenant_id,
                refund.id,
                CompleteRefundInput {
                    metadata: serde_json::json!({"step": "refund-completed"}),
                },
            )
            .await
            .expect("payment service should complete refund")
            .status,
        "refunded"
    );
}

#[tokio::test]
async fn fulfillment_service_supports_shipping_and_delivery_on_migrated_schema() {
    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let service = FulfillmentService::new(db.clone());
    let order_service = selected_order_service(db.clone());
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;

    // The fulfillment integrity trigger requires customer_id to reference a
    // real customer in the same tenant; a random UUID no longer passes.
    let customer = CustomerService::new(db.clone())
        .create_customer(tenant_id, create_customer_input())
        .await
        .expect("customer service should create customer for fulfillment smoke");
    let mut order_input = create_order_input();
    order_input.customer_id = Some(customer.id);

    let order = order_service
        .create_order(tenant_id, actor_id, order_input)
        .await
        .expect("order service should create order for fulfillment smoke");

    let option = service
        .create_shipping_option(tenant_id, create_shipping_option_input())
        .await
        .expect("fulfillment service should create shipping option");
    let fulfillment = service
        .create_fulfillment(
            tenant_id,
            CreateFulfillmentInput {
                order_id: order.id,
                shipping_option_id: Some(option.id),
                customer_id: Some(customer.id),
                carrier: None,
                tracking_number: None,
                items: None,
                metadata: serde_json::json!({"source": "migration-smoke"}),
            },
        )
        .await
        .expect("fulfillment service should create fulfillment");
    let shipped = service
        .ship_fulfillment(
            rustok_api::PortContext::new(
                tenant_id.to_string(),
                rustok_api::PortActor::user(actor_id.to_string()),
                "en",
                "migrated-fulfillment-ship",
            ),
            fulfillment.id,
            ShipFulfillmentInput {
                carrier: "dhl".to_string(),
                tracking_number: "trk_987".to_string(),
                items: None,
                metadata: serde_json::json!({"step": "shipped"}),
            },
        )
        .await
        .expect("fulfillment service should ship");
    let delivered = service
        .deliver_fulfillment(
            tenant_id,
            shipped.id,
            DeliverFulfillmentInput {
                delivered_note: Some("front-desk".to_string()),
                items: None,
                metadata: serde_json::json!({"step": "delivered"}),
            },
        )
        .await
        .expect("fulfillment service should deliver");
    assert_eq!(delivered.status, "delivered");
}

#[tokio::test]
async fn inventory_service_supports_normalized_inventory_on_migrated_schema() {
    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let event_bus = mock_non_durable_event_bus();
    let catalog = CatalogService::new(db.clone(), event_bus.clone());
    let inventory = InventoryService::new(
        rustok_inventory::InventoryProductAvailabilityRuntime::from_native_ports(
            rustok_product::in_process_product_inventory_reference_ports(&db),
        ),
        db.clone(),
        event_bus,
    );
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;

    let product = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("catalog create_product should work before inventory smoke");
    let variant_id = product.variants[0].id;
    inventory
        .set_inventory(tenant_id, actor_id, variant_id, 20)
        .await
        .expect("inventory service should initialize inventory");
    inventory
        .reserve(
            &rustok_api::PortContext::new(
                tenant_id.to_string(),
                rustok_api::PortActor::user(actor_id.to_string()),
                "en",
                "migrated-inventory-reserve",
            )
            .with_deadline(std::time::Duration::from_secs(2))
            .with_idempotency_key("migrated-inventory-reserve"),
            variant_id,
            6,
        )
        .await
        .expect("inventory service should reserve inventory");

    let item = entities::inventory_item::Entity::find()
        .filter(entities::inventory_item::Column::VariantId.eq(variant_id))
        .one(&db)
        .await
        .expect("inventory item query should succeed")
        .expect("inventory item should exist");
    let level = entities::inventory_level::Entity::find()
        .filter(entities::inventory_level::Column::InventoryItemId.eq(item.id))
        .one(&db)
        .await
        .expect("inventory level query should succeed")
        .expect("inventory level should exist");
    let reservations = entities::reservation_item::Entity::find()
        .filter(entities::reservation_item::Column::InventoryItemId.eq(item.id))
        .count(&db)
        .await
        .expect("reservation query should succeed");

    assert_eq!(level.stocked_quantity, 20);
    assert_eq!(level.reserved_quantity, 6);
    assert_eq!(reservations, 1);
    assert!(
        inventory
            .check_availability(tenant_id, variant_id, 14)
            .await
            .expect("availability check should succeed")
    );
    assert!(
        !inventory
            .check_availability(tenant_id, variant_id, 15)
            .await
            .expect("availability check should succeed")
    );
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn order_service_supports_order_lifecycle_on_migrated_schema() {
    use rustok_migrations::{Migrator, execution::StepRunner};
    use rustok_test_utils::{
        postgres_fixture::with_postgres_databases_from_template0, unique_postgres_database_name,
    };
    use sea_orm_migration::prelude::MigratorTrait;

    let admin_url = std::env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL").expect(
        "RUSTOK_MIGRATION_SMOKE_ADMIN_URL must name a disposable PostgreSQL admin database",
    );
    let name = unique_postgres_database_name("rustok_order_migrated_schema");
    with_postgres_databases_from_template0(&admin_url, [&name], |[owner]| async move {
        const VARIANT_IMAGE_STEP: &str = "m20261214_000055_add_variant_image_attachment";
        let inventory = Migrator::inventory()?;
        assert!(
            inventory
                .migrations()
                .iter()
                .any(|name| name == VARIANT_IMAGE_STEP),
            "the production checkout composition must retain the PostgreSQL-only step"
        );
        assert!(!rustok_migrations::sqlite_test_migration_is_compatible(
            VARIANT_IMAGE_STEP
        ));
        let mut runner = StepRunner::connect(owner.url(), inventory.into_migrations()).await?;
        let applied = async {
            while runner.apply_next().await?.is_some() {}
            Ok::<_, rustok_migrations::execution::ExecutionError>(())
        }
        .await;
        let closed = runner.close().await;
        // Report the failed migration only after closing the runner; these
        // migrations execute against a disposable database with synthetic data.
        match (applied, closed) {
            (Ok(()), Ok(())) => {}
            (Err(error), Ok(())) => panic!("selected migration failed: {error}"),
            (Ok(()), Err(error)) => return Err(error.into()),
            (Err(error), Err(_)) => {
                panic!("selected migration failed: {error}; runner close also failed")
            }
        }
        let db = owner.connection();
        assert!(
            Migrator::get_pending_migrations_read_only(&db)
                .await?
                .is_empty(),
            "the selected production migration inventory must be fully applied"
        );
        exercise_order_lifecycle_on_migrated_schema(db).await;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    })
    .await
    .expect("isolated PostgreSQL migration and Order lifecycle must succeed");
}

async fn exercise_order_lifecycle_on_migrated_schema(db: DatabaseConnection) {
    use sea_orm_migration::sea_orm::{ActiveModelTrait, Set};

    let service = selected_order_service(db.clone());
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let mut tenant = rustok_tenant::entities::tenant::ActiveModel::new(
        "Migration Test Tenant",
        &format!("migration-test-tenant-{tenant_id}"),
    );
    tenant.id = Set(tenant_id);
    tenant.insert(&db).await.expect("seed actual tenant");
    let mut customer_input = create_customer_input();
    customer_input.user_id = None;
    let customer = CustomerService::new(db.clone())
        .create_customer(tenant_id, customer_input)
        .await
        .expect("seed actual customer");
    let mut order_input = create_order_input();
    order_input.customer_id = Some(customer.id);

    let order = service
        .create_order(tenant_id, actor_id, order_input)
        .await
        .expect("order service should create order");
    assert_eq!(order.line_items.len(), 2);
    let order = service
        .confirm_order(tenant_id, actor_id, order.id)
        .await
        .expect("order should confirm");
    let order = service
        .mark_paid(
            tenant_id,
            actor_id,
            order.id,
            "pay_123".to_string(),
            "manual".to_string(),
        )
        .await
        .expect("order should be payable");
    let order = service
        .ship_order(
            tenant_id,
            actor_id,
            order.id,
            "trk_123".to_string(),
            "dhl".to_string(),
        )
        .await
        .expect("order should be shippable");
    let order = service
        .deliver_order(
            tenant_id,
            actor_id,
            order.id,
            Some("front-desk".to_string()),
        )
        .await
        .expect("order should be deliverable");
    assert_eq!(order.status, "delivered");
    assert_eq!(order.delivered_signature.as_deref(), Some("front-desk"));
}

#[tokio::test]
async fn ecommerce_migrations_create_expected_tables() {
    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let tables = load_sqlite_tables(&db).await;

    for table in [
        "products",
        "product_translations",
        "product_images",
        "product_image_translations",
        "product_variant_axes",
        "product_variant_axis_values",
        "product_variants",
        "product_variant_translations",
        "price_lists",
        "prices",
        "regions",
        "carts",
        "cart_line_items",
        "cart_line_item_translations",
        "cart_tax_lines",
        "customers",
        "payment_collections",
        "payments",
        "refunds",
        "shipping_options",
        "fulfillments",
        "stock_locations",
        "inventory_items",
        "inventory_levels",
        "reservation_items",
        "orders",
        "order_line_items",
        "order_line_item_translations",
        "order_tax_lines",
    ] {
        assert!(tables.contains(table), "missing migrated table `{table}`");
    }
}

#[tokio::test]
async fn catalog_service_supports_multilingual_catalog_data_on_migrated_schema() {
    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let service = CatalogService::new(db.clone(), mock_non_durable_event_bus());
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;

    let created = service
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("catalog create_product should work");
    assert!(created.translations.iter().any(|item| item.locale == "en"));
    assert!(created.translations.iter().any(|item| item.locale == "ru"));
    assert_eq!(created.variants[0].translations.len(), 2);

    let fetched = service
        .get_product(tenant_id, created.id)
        .await
        .expect("catalog get_product should work");
    assert!(fetched.translations.iter().any(|item| item.locale == "en"));
    assert!(fetched.translations.iter().any(|item| item.locale == "ru"));
    assert_eq!(fetched.variants[0].translations.len(), 2);
}

async fn seed_tenant(db: &DatabaseConnection, tenant_id: Uuid) {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO tenants (id, name, slug, domain, settings, default_locale, is_active, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        vec![
            tenant_id.into(),
            "Migration Test Tenant".into(),
            format!("migration-test-tenant-{tenant_id}").into(),
            sea_orm_migration::sea_orm::Value::String(None),
            serde_json::json!({}).to_string().into(),
            "en".into(),
            true.into(),
        ],
    ))
    .await
    .expect("failed to seed tenant");
}

async fn seed_tenant_locale(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    locale: &str,
    is_default: bool,
) {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO tenant_locales (id, tenant_id, locale, name, native_name, is_default, is_enabled, fallback_locale, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)",
        vec![
            Uuid::new_v4().into(),
            tenant_id.into(),
            locale.into(),
            locale.into(),
            locale.into(),
            is_default.into(),
            true.into(),
            sea_orm_migration::sea_orm::Value::String(None),
        ],
    ))
    .await
    .expect("failed to seed tenant locale");
}

fn create_product_input() -> CreateProductInput {
    CreateProductInput {
        attribute_values: Default::default(),
        brands: Vec::new(),
        translations: vec![
            ProductTranslationInput {
                locale: "en".to_string(),
                title: "Migration-backed Product".to_string(),
                description: Some("English translation".to_string()),
                handle: Some(format!("migration-backed-{}", Uuid::new_v4())),
                meta_title: Some("EN meta".to_string()),
                meta_description: Some("EN description".to_string()),
            },
            ProductTranslationInput {
                locale: "ru".to_string(),
                title: "Migration-backed RU product".to_string(),
                description: Some("Russian localization".to_string()),
                handle: Some(format!("migration-backed-ru-{}", Uuid::new_v4())),
                meta_title: Some("RU meta".to_string()),
                meta_description: Some("RU description".to_string()),
            },
        ],
        variant_axes: Vec::new(),
        variants: vec![CreateVariantInput {
            sku: Some(format!("SKU-{}", Uuid::new_v4())),
            barcode: None,
            shipping_profile_slug: None,
            axis_values: vec![],
            attribute_values: vec![],
            prices: vec![PriceInput {
                currency_code: "USD".to_string(),
                channel_id: None,
                channel_slug: None,
                amount: decimal("99.99"),
                compare_at_amount: Some(decimal("149.99")),
            }],
            inventory_quantity: 10,
            inventory_policy: "deny".to_string(),
            weight: Some(decimal("1.5")),
            weight_unit: Some("kg".to_string()),
        }],
        seller_id: None,
        vendor: Some("Migration Test Vendor".to_string()),
        product_type: Some("Physical".to_string()),
        shipping_profile_slug: None,
        primary_category_id: None,
        tags: Vec::new(),
        publish: false,
        metadata: serde_json::json!({"source": "migration-smoke"}),
    }
}

fn create_order_input() -> CreateOrderInput {
    CreateOrderInput {
        customer_id: Some(Uuid::new_v4()),
        currency_code: "usd".to_string(),
        shipping_total: Decimal::ZERO,
        line_items: vec![
            CreateOrderLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                shipping_profile_slug: Some("default".to_string()),
                seller_id: None,
                sku: Some(format!("ORD-SKU-{}", Uuid::new_v4())),
                title: "Migration order product".to_string(),
                quantity: 2,
                unit_price: decimal("29.99"),
                metadata: serde_json::json!({"source": "migration-smoke", "slot": 1}),
            },
            CreateOrderLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                shipping_profile_slug: Some("default".to_string()),
                seller_id: None,
                sku: Some(format!("ORD-ADDON-{}", Uuid::new_v4())),
                title: "Migration add-on".to_string(),
                quantity: 1,
                unit_price: decimal("5.00"),
                metadata: serde_json::json!({"source": "migration-smoke", "slot": 2}),
            },
        ],
        adjustments: Vec::new(),
        tax_lines: Vec::new(),
        metadata: serde_json::json!({"source": "migration-smoke"}),
    }
}

fn create_cart_input() -> CreateCartInput {
    CreateCartInput {
        customer_id: Some(Uuid::new_v4()),
        email: Some("migration-buyer@example.com".to_string()),
        region_id: None,
        country_code: None,
        locale_code: None,
        selected_shipping_option_id: None,
        currency_code: "usd".to_string(),
        metadata: serde_json::json!({"source": "migration-smoke"}),
    }
}

fn create_cart_line_item_input() -> AddCartLineItemInput {
    AddCartLineItemInput {
        product_id: Some(Uuid::new_v4()),
        variant_id: Some(Uuid::new_v4()),
        fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
        shipping_profile_slug: Some("default".to_string()),
        sku: Some(format!("CART-SKU-{}", Uuid::new_v4())),
        title: "Migration cart product".to_string(),
        quantity: 2,
        unit_price: decimal("15.50"),
        metadata: serde_json::json!({"source": "migration-smoke"}),
    }
}

fn create_customer_input() -> CreateCustomerInput {
    CreateCustomerInput {
        user_id: Some(Uuid::new_v4()),
        email: "migration-customer@example.com".to_string(),
        first_name: Some("Migration".to_string()),
        last_name: Some("Customer".to_string()),
        phone: Some("+123456789".to_string()),
        locale: Some("en".to_string()),
        metadata: serde_json::json!({"source": "migration-smoke"}),
    }
}

fn create_payment_collection_input() -> CreatePaymentCollectionInput {
    CreatePaymentCollectionInput {
        cart_id: Some(Uuid::new_v4()),
        order_id: Some(Uuid::new_v4()),
        customer_id: Some(Uuid::new_v4()),
        currency_code: "usd".to_string(),
        amount: decimal("59.99"),
        metadata: serde_json::json!({"source": "migration-smoke"}),
    }
}

fn create_shipping_option_input() -> CreateShippingOptionInput {
    CreateShippingOptionInput {
        translations: vec![ShippingOptionTranslationInput {
            locale: "en".to_string(),
            name: "Migration Shipping".to_string(),
        }],
        currency_code: "usd".to_string(),
        amount: decimal("12.50"),
        provider_id: None,
        allowed_shipping_profile_slugs: None,
        metadata: serde_json::json!({"source": "migration-smoke"}),
    }
}

fn decimal(value: &str) -> Decimal {
    Decimal::from_str(value).expect("valid decimal")
}
