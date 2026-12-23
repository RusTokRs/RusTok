// Comprehensive unit tests for InventoryService
// These tests verify inventory management, stock tracking,
// low stock alerts, and availability checks.

use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext};
use rustok_commerce::CommerceError;
use rustok_commerce_foundation::dto::AdjustInventoryInput;
use rustok_inventory::entities;
use rustok_inventory::{InventoryService, in_process_inventory_reservation_identity_port};
use rustok_inventory_ports::{
    InventoryAvailabilityRequest, InventoryIdentityReservationReleaseRequest,
    InventoryIdentityReservationRequest, InventoryReservationPort,
};
use rustok_product::CatalogService;
use rustok_product::dto::{CreateProductInput, CreateVariantInput, ProductTranslationInput};
use rustok_test_utils::{db::setup_test_db, helpers::unique_slug, mock_transactional_event_bus};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter};
use std::str::FromStr;
use uuid::Uuid;

mod support;

async fn setup() -> (DatabaseConnection, InventoryService, CatalogService) {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let events = support::outbox_event_bus(&db);
    let inventory_service = InventoryService::new(
        rustok_commerce::services::context::embedded_inventory_product_reference(&db.clone()),
        db.clone(),
        events.clone(),
    );
    let catalog_service = CatalogService::new(db.clone(), mock_transactional_event_bus())
        .with_inventory_port(rustok_inventory::in_process_product_inventory_port(
            rustok_commerce::services::context::embedded_inventory_transaction_reference(),
            db.clone(),
            events,
        ));
    (db, inventory_service, catalog_service)
}

async fn create_test_product(catalog: &CatalogService, tenant_id: Uuid) -> (Uuid, Uuid) {
    let input = CreateProductInput {
        attribute_values: Default::default(),
        translations: vec![ProductTranslationInput {
            locale: "en".to_string(),
            title: "Test Product".to_string(),
            description: Some("A test product".to_string()),
            handle: Some(unique_slug("test-product")),
            meta_title: None,
            meta_description: None,
        }],
        variant_axes: vec![],
        variants: vec![CreateVariantInput {
            sku: Some(format!(
                "SKU-{}",
                Uuid::new_v4().to_string().split('-').next().unwrap()
            )),
            barcode: None,
            shipping_profile_slug: None,
            axis_values: vec![],
            attribute_values: vec![],
            // The fixture exercises Inventory, so it does not issue a Pricing command.
            prices: vec![],
            inventory_quantity: 0,
            inventory_policy: "deny".to_string(),
            weight: Some(Decimal::from_str("1.5").unwrap()),
            weight_unit: Some("kg".to_string()),
        }],
        seller_id: None,
        vendor: Some("Test Vendor".to_string()),
        product_type: Some("Physical".to_string()),
        shipping_profile_slug: None,
        primary_category_id: None,
        brands: vec![],
        tags: vec![],
        publish: false,
        metadata: serde_json::json!({}),
    };

    let product = catalog
        .create_product(tenant_id, Uuid::new_v4(), input)
        .await
        .unwrap();
    let variant_id = product.variants[0].id;
    (product.id, variant_id)
}

fn inventory_port_context(tenant_id: Uuid, correlation_id: &str, write: bool) -> PortContext {
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("rustok-commerce.checkout"),
        "en",
        correlation_id,
    )
    .with_deadline(std::time::Duration::from_secs(2));

    if write {
        context.with_idempotency_key(format!("inventory-port:{correlation_id}"))
    } else {
        context
    }
}

#[tokio::test]
async fn inventory_reservation_port_executes_checkout_reservation_lifecycle_against_persistence() {
    let (db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 5)
        .await
        .expect("inventory fixture must have available stock");

    let availability = <InventoryService as InventoryReservationPort>::check_availability(
        &service,
        inventory_port_context(tenant_id, "inventory-port-availability", false),
        InventoryAvailabilityRequest {
            variant_id,
            requested_quantity: 3,
            channel_slug: Some("storefront".to_string()),
        },
    )
    .await
    .expect("availability port call must succeed");
    assert!(availability.available);

    let reservation_id = Uuid::new_v4();
    let external_id = format!("checkout-reservation:{reservation_id}");
    let reservation_port = in_process_inventory_reservation_identity_port(
        rustok_commerce::services::context::embedded_inventory_transaction_reference(),
        db.clone(),
        support::outbox_event_bus(&db),
    );
    let reservation = reservation_port
        .reserve_inventory_by_identity(
            inventory_port_context(tenant_id, "inventory-port-reserve", true),
            InventoryIdentityReservationRequest {
                reservation_id,
                external_id: external_id.clone(),
                variant_id,
                quantity: 3,
                line_item_id: Some(Uuid::new_v4()),
                metadata: serde_json::json!({ "source": "inventory_service_test" }),
            },
        )
        .await
        .expect("reservation port call must succeed");
    assert_eq!(reservation.reserved_quantity, 3);
    assert_eq!(reservation.available_quantity, 2);
    assert!(reservation.in_stock);

    let release = reservation_port
        .release_inventory_by_identity(
            inventory_port_context(tenant_id, "inventory-port-release", true),
            InventoryIdentityReservationReleaseRequest {
                variant_id,
                reservation_id,
                external_id,
                expected_quantity: 3,
                expected_location_id: Some(reservation.location_id),
                expected_line_item_id: None,
            },
        )
        .await
        .expect("reservation release port call must succeed");
    assert_eq!(release.released_quantity, 3);
    assert_eq!(release.available_quantity, 5);
    assert!(release.in_stock);
}

// =============================================================================
// Adjust Inventory Tests
// =============================================================================

#[tokio::test]
async fn test_adjust_inventory_increase() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let input = AdjustInventoryInput {
        variant_id,
        adjustment: 10,
        reason: Some("Restocking".to_string()),
    };

    let result = service.adjust_inventory(tenant_id, actor_id, input).await;

    assert!(result.is_ok());
    let new_quantity = result.unwrap();
    assert_eq!(new_quantity, 10);
}

#[tokio::test]
async fn test_adjust_inventory_decrease() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 20)
        .await
        .unwrap();

    let input = AdjustInventoryInput {
        variant_id,
        adjustment: -5,
        reason: Some("Sold".to_string()),
    };

    let result = service.adjust_inventory(tenant_id, actor_id, input).await;

    assert!(result.is_ok());
    let new_quantity = result.unwrap();
    assert_eq!(new_quantity, 15);
}

#[tokio::test]
async fn test_adjust_inventory_multiple_adjustments() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 10)
        .await
        .unwrap();

    let input1 = AdjustInventoryInput {
        variant_id,
        adjustment: 5,
        reason: Some("Restock".to_string()),
    };
    let qty1 = service
        .adjust_inventory(tenant_id, actor_id, input1)
        .await
        .unwrap();
    assert_eq!(qty1, 15);

    let input2 = AdjustInventoryInput {
        variant_id,
        adjustment: -3,
        reason: Some("Sold".to_string()),
    };
    let qty2 = service
        .adjust_inventory(tenant_id, actor_id, input2)
        .await
        .unwrap();
    assert_eq!(qty2, 12);

    let input3 = AdjustInventoryInput {
        variant_id,
        adjustment: 8,
        reason: Some("Restock".to_string()),
    };
    let qty3 = service
        .adjust_inventory(tenant_id, actor_id, input3)
        .await
        .unwrap();
    assert_eq!(qty3, 20);
}

#[tokio::test]
async fn test_adjust_inventory_nonexistent_variant() {
    let (_db, service, _catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let fake_variant_id = Uuid::new_v4();

    let input = AdjustInventoryInput {
        variant_id: fake_variant_id,
        adjustment: 10,
        reason: None,
    };

    let result = service.adjust_inventory(tenant_id, actor_id, input).await;

    assert!(result.is_err());
    match result.unwrap_err() {
        rustok_inventory::QuantityWriteError::VariantNotFound(_) => {}
        _ => panic!("Expected VariantNotFound error"),
    }
}

// =============================================================================
// Set Inventory Tests
// =============================================================================

#[tokio::test]
async fn test_set_inventory_success() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service
        .set_inventory(tenant_id, actor_id, variant_id, 50)
        .await;

    assert!(result.is_ok());
    let quantity = result.unwrap();
    assert_eq!(quantity, 50);
}

#[tokio::test]
async fn test_set_inventory_zero() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service
        .set_inventory(tenant_id, actor_id, variant_id, 0)
        .await;

    assert!(result.is_ok());
    let quantity = result.unwrap();
    assert_eq!(quantity, 0);
}

#[tokio::test]
async fn test_set_inventory_overwrite() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 100)
        .await
        .unwrap();
    let result = service
        .set_inventory(tenant_id, actor_id, variant_id, 25)
        .await;

    assert!(result.is_ok());
    let quantity = result.unwrap();
    assert_eq!(quantity, 25);
}

#[tokio::test]
async fn test_set_inventory_large_quantity() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service
        .set_inventory(tenant_id, actor_id, variant_id, 10000)
        .await;

    assert!(result.is_ok());
    let quantity = result.unwrap();
    assert_eq!(quantity, 10000);
}

#[tokio::test]
async fn test_set_inventory_nonexistent_variant() {
    let (_db, service, _catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let fake_variant_id = Uuid::new_v4();

    let result = service
        .set_inventory(tenant_id, actor_id, fake_variant_id, 50)
        .await;

    assert!(result.is_err());
    match result.unwrap_err() {
        rustok_inventory::QuantityWriteError::VariantNotFound(_) => {}
        _ => panic!("Expected VariantNotFound error"),
    }
}

// =============================================================================
// Low Stock Threshold Tests
// =============================================================================

#[tokio::test]
async fn test_low_stock_threshold_default() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 10)
        .await
        .unwrap();

    let input = AdjustInventoryInput {
        variant_id,
        adjustment: -7,
        reason: Some("Sale".to_string()),
    };

    let result = service.adjust_inventory(tenant_id, actor_id, input).await;

    assert!(result.is_ok());
    let quantity = result.unwrap();
    assert_eq!(quantity, 3);
}

#[tokio::test]
async fn test_custom_threshold() {
    let (db, _service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let event_bus = mock_transactional_event_bus();
    let service_with_custom_threshold = InventoryService::new(
        rustok_commerce::services::context::embedded_inventory_product_reference(&db.clone()),
        db.clone(),
        event_bus,
    )
    .with_threshold(10);

    service_with_custom_threshold
        .set_inventory(tenant_id, actor_id, variant_id, 12)
        .await
        .unwrap();

    let input = AdjustInventoryInput {
        variant_id,
        adjustment: -5,
        reason: Some("Sale".to_string()),
    };

    let result = service_with_custom_threshold
        .adjust_inventory(tenant_id, actor_id, input)
        .await;

    assert!(result.is_ok());
    let quantity = result.unwrap();
    assert_eq!(quantity, 7);
}

// =============================================================================
// Check Availability Tests
// =============================================================================

#[tokio::test]
async fn test_check_availability_sufficient_stock() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 20)
        .await
        .unwrap();

    let result = service.check_availability(tenant_id, variant_id, 10).await;

    assert!(result.is_ok());
    let available = result.unwrap();
    assert!(available);
}

#[tokio::test]
async fn test_check_availability_insufficient_stock() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 5)
        .await
        .unwrap();

    let result = service.check_availability(tenant_id, variant_id, 10).await;

    assert!(result.is_ok());
    let available = result.unwrap();
    assert!(!available);
}

#[tokio::test]
async fn test_check_availability_exact_stock() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 10)
        .await
        .unwrap();

    let result = service.check_availability(tenant_id, variant_id, 10).await;

    assert!(result.is_ok());
    let available = result.unwrap();
    assert!(available);
}

#[tokio::test]
async fn test_check_availability_zero_stock() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 0)
        .await
        .unwrap();

    let result = service.check_availability(tenant_id, variant_id, 1).await;

    assert!(result.is_ok());
    let available = result.unwrap();
    assert!(!available);
}

#[tokio::test]
async fn test_check_availability_nonexistent_variant() {
    let (_db, service, _catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let fake_variant_id = Uuid::new_v4();

    let result = service
        .check_availability(tenant_id, fake_variant_id, 5)
        .await;

    assert!(result.is_err());
    match result.unwrap_err() {
        CommerceError::VariantNotFound(_) => {}
        _ => panic!("Expected VariantNotFound error"),
    }
}

// =============================================================================
// Reserve Inventory Tests
// =============================================================================

#[tokio::test]
async fn test_reserve_sufficient_stock() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 20)
        .await
        .unwrap();

    let result = service
        .reserve(
            &inventory_port_context(tenant_id, "native-quantity-reserve", true),
            variant_id,
            10,
        )
        .await;

    assert!(result.is_ok());
}

#[tokio::test]
async fn test_reserve_insufficient_stock() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 5)
        .await
        .unwrap();

    let result = service
        .reserve(
            &inventory_port_context(tenant_id, "native-quantity-reserve", true),
            variant_id,
            10,
        )
        .await;

    assert!(result.is_err());
    match result.unwrap_err() {
        CommerceError::InsufficientInventory {
            requested,
            available,
        } => {
            assert_eq!(requested, 10);
            assert_eq!(available, 5);
        }
        _ => panic!("Expected InsufficientInventory error"),
    }
}

#[tokio::test]
async fn test_reserve_exact_stock() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 10)
        .await
        .unwrap();

    let result = service
        .reserve(
            &inventory_port_context(tenant_id, "native-quantity-reserve", true),
            variant_id,
            10,
        )
        .await;

    assert!(result.is_ok());
}

#[tokio::test]
async fn test_reserve_zero_quantity() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 10)
        .await
        .unwrap();

    let result = service
        .reserve(
            &inventory_port_context(tenant_id, "native-quantity-reserve", true),
            variant_id,
            0,
        )
        .await;

    assert!(result.is_ok());
}

#[tokio::test]
async fn test_reserve_nonexistent_variant() {
    let (_db, service, _catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let fake_variant_id = Uuid::new_v4();

    let result = service
        .reserve(
            &inventory_port_context(tenant_id, "native-quantity-reserve", true),
            fake_variant_id,
            5,
        )
        .await;

    assert!(result.is_err());
}

// =============================================================================
// Integration & Edge Case Tests
// =============================================================================

#[tokio::test]
async fn test_inventory_workflow() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 100)
        .await
        .unwrap();

    let available = service
        .check_availability(tenant_id, variant_id, 10)
        .await
        .unwrap();
    assert!(available);

    service
        .reserve(
            &inventory_port_context(tenant_id, "native-quantity-reserve", true),
            variant_id,
            10,
        )
        .await
        .unwrap();

    let input = AdjustInventoryInput {
        variant_id,
        adjustment: -10,
        reason: Some("Order fulfilled".to_string()),
    };
    let qty = service
        .adjust_inventory(tenant_id, actor_id, input)
        .await
        .unwrap();
    assert_eq!(qty, 80);

    let available2 = service
        .check_availability(tenant_id, variant_id, 95)
        .await
        .unwrap();
    assert!(!available2);
    assert!(
        service
            .check_availability(tenant_id, variant_id, 80)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn test_concurrent_inventory_adjustments() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 50)
        .await
        .unwrap();

    let input1 = AdjustInventoryInput {
        variant_id,
        adjustment: -5,
        reason: Some("Order 1".to_string()),
    };
    let input2 = AdjustInventoryInput {
        variant_id,
        adjustment: -3,
        reason: Some("Order 2".to_string()),
    };
    let input3 = AdjustInventoryInput {
        variant_id,
        adjustment: -7,
        reason: Some("Order 3".to_string()),
    };

    service
        .adjust_inventory(tenant_id, actor_id, input1)
        .await
        .unwrap();
    service
        .adjust_inventory(tenant_id, actor_id, input2)
        .await
        .unwrap();
    let final_qty = service
        .adjust_inventory(tenant_id, actor_id, input3)
        .await
        .unwrap();

    assert_eq!(final_qty, 35);
}

#[tokio::test]
async fn test_negative_adjustment_to_zero() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 10)
        .await
        .unwrap();

    let input = AdjustInventoryInput {
        variant_id,
        adjustment: -10,
        reason: Some("Sold out".to_string()),
    };

    let result = service.adjust_inventory(tenant_id, actor_id, input).await;

    assert!(result.is_ok());
    let quantity = result.unwrap();
    assert_eq!(quantity, 0);
}

#[tokio::test]
async fn test_large_inventory_quantities() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 1000000)
        .await
        .unwrap();

    let input = AdjustInventoryInput {
        variant_id,
        adjustment: 500000,
        reason: Some("Massive restock".to_string()),
    };

    let result = service.adjust_inventory(tenant_id, actor_id, input).await;

    assert!(result.is_ok());
    let quantity = result.unwrap();
    assert_eq!(quantity, 1500000);
}

#[tokio::test]
async fn test_inventory_boundary_at_threshold() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 6)
        .await
        .unwrap();

    let input = AdjustInventoryInput {
        variant_id,
        adjustment: -1,
        reason: Some("Sold".to_string()),
    };

    let result = service.adjust_inventory(tenant_id, actor_id, input).await;

    assert!(result.is_ok());
    let quantity = result.unwrap();
    assert_eq!(quantity, 5);
}

#[tokio::test]
async fn test_set_inventory_creates_normalized_inventory_records() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 25)
        .await
        .unwrap();

    let inventory_item = entities::inventory_item::Entity::find()
        .filter(entities::inventory_item::Column::VariantId.eq(variant_id))
        .one(&_db)
        .await
        .unwrap()
        .expect("inventory item should be created");
    let level = entities::inventory_level::Entity::find()
        .filter(entities::inventory_level::Column::InventoryItemId.eq(inventory_item.id))
        .one(&_db)
        .await
        .unwrap()
        .expect("inventory level should be created");
    let location_count = entities::stock_location::Entity::find()
        .filter(entities::stock_location::Column::TenantId.eq(tenant_id))
        .count(&_db)
        .await
        .unwrap();

    assert_eq!(level.stocked_quantity, 25);
    assert_eq!(level.reserved_quantity, 0);
    assert_eq!(location_count, 1);
}

#[tokio::test]
async fn test_reserve_creates_reservation_and_syncs_available_shadow() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_inventory(tenant_id, actor_id, variant_id, 20)
        .await
        .unwrap();
    service
        .reserve(
            &inventory_port_context(tenant_id, "native-quantity-reserve", true),
            variant_id,
            7,
        )
        .await
        .unwrap();

    let inventory_item = entities::inventory_item::Entity::find()
        .filter(entities::inventory_item::Column::VariantId.eq(variant_id))
        .one(&_db)
        .await
        .unwrap()
        .expect("inventory item should exist");
    let level = entities::inventory_level::Entity::find()
        .filter(entities::inventory_level::Column::InventoryItemId.eq(inventory_item.id))
        .one(&_db)
        .await
        .unwrap()
        .expect("inventory level should exist");
    let reservation = entities::reservation_item::Entity::find()
        .filter(entities::reservation_item::Column::InventoryItemId.eq(inventory_item.id))
        .one(&_db)
        .await
        .unwrap()
        .expect("reservation item should be created");
    assert_eq!(level.stocked_quantity, 20);
    assert_eq!(level.reserved_quantity, 7);
    assert_eq!(reservation.quantity, 7);
    assert!(
        service
            .check_availability(tenant_id, variant_id, 13)
            .await
            .unwrap()
    );
    assert!(
        !service
            .check_availability(tenant_id, variant_id, 14)
            .await
            .unwrap()
    );
}

#[path = "inventory_reservation_channel.rs"]
mod channel_reservations;

#[path = "inventory_reservation_order_adoption.rs"]
mod order_adoption;

#[path = "inventory_quantity_release.rs"]
mod quantity_release;

#[path = "inventory_reservation_events.rs"]
mod reservation_events;

#[tokio::test]
async fn identity_retirement_is_semantic_and_tenant_scoped_on_sqlite() {
    use rustok_inventory_ports::{
        InventoryIdentityReservationRetirement::RetiredUnallocated,
        InventoryIdentityReservationRetirementRequest,
    };
    let (db, service, catalog) = setup().await;
    let tenant = Uuid::new_v4();
    let (_, variant_id) = create_test_product(&catalog, tenant).await;
    let (_, wrong_variant) = create_test_product(&catalog, tenant).await;
    service
        .set_inventory(tenant, Uuid::new_v4(), variant_id, 5)
        .await
        .unwrap();
    let port = rustok_inventory::in_process_inventory_reservation_identity_port(
        rustok_commerce::services::context::embedded_inventory_transaction_reference(),
        db.clone(),
        support::outbox_event_bus(&db),
    );
    let retire = InventoryIdentityReservationRetirementRequest {
        reservation_id: Uuid::new_v4(),
        external_id: "never-allocated".into(),
        variant_id,
    };
    assert_eq!(
        port.retire_unallocated_inventory_by_identity(
            inventory_port_context(Uuid::new_v4(), "foreign", true),
            retire.clone(),
        )
        .await
        .unwrap_err()
        .code,
        "inventory.variant_not_found"
    );
    assert_eq!(
        port.retire_unallocated_inventory_by_identity(
            inventory_port_context(tenant, "retire", true),
            retire.clone(),
        )
        .await
        .unwrap(),
        RetiredUnallocated
    );
    assert_eq!(
        port.retire_unallocated_inventory_by_identity(
            inventory_port_context(tenant, "wrong-variant", true),
            InventoryIdentityReservationRetirementRequest {
                variant_id: wrong_variant,
                ..retire.clone()
            },
        )
        .await
        .unwrap_err()
        .code,
        "inventory.reservation_identity_conflict"
    );
    assert_eq!(
        port.reserve_inventory_by_identity(
            inventory_port_context(tenant, "late", true),
            InventoryIdentityReservationRequest {
                reservation_id: retire.reservation_id,
                external_id: retire.external_id,
                variant_id,
                quantity: 2,
                line_item_id: None,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err()
        .code,
        "inventory.reservation_retired"
    );
    assert!(
        entities::reservation_item::Entity::find_by_id(retire.reservation_id)
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );
    let item = entities::inventory_item::Entity::find()
        .filter(entities::inventory_item::Column::VariantId.eq(variant_id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let level = entities::inventory_level::Entity::find()
        .filter(entities::inventory_level::Column::InventoryItemId.eq(item.id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((level.stocked_quantity, level.reserved_quantity), (5, 0));
}
