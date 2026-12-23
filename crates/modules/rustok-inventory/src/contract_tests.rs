use rustok_core::module::{ModuleKind, RusToKModule};

use crate::InventoryModule;

#[test]
fn crate_api_defines_minimal_contract_sections() {
    let api = include_str!("../CRATE_API.md");
    for marker in [
        "## Public Modules",
        "## Platform Capability Bindings",
        "## Domain Collaborations",
        "## Minimum Contract Set",
        "### Input DTOs/Commands",
        "### Domain Invariants",
        "### Events / Outbox Side Effects",
        "### Errors / Failure Codes",
    ] {
        assert!(
            api.contains(marker),
            "CRATE_API.md must contain section: {marker}"
        );
    }
}

#[test]
fn module_contract_metadata_matches() {
    let module = InventoryModule::new();
    assert_eq!(module.slug(), "inventory");
    assert_eq!(module.name(), "Inventory");
    assert_eq!(module.kind(), ModuleKind::Optional);
    assert_eq!(module.dependencies(), &["events", "product"]);
}

#[test]
fn public_port_paths_use_the_same_admitted_owner_boundaries() {
    use std::any::TypeId;

    assert_eq!(
        TypeId::of::<crate::ports::PersistentInventoryReservationIdentityPort>(),
        TypeId::of::<crate::PersistentInventoryReservationIdentityPort>(),
    );
    assert_eq!(
        TypeId::of::<crate::ports::PersistentInventoryReservationIdentityPort>(),
        TypeId::of::<crate::reservation_owner_context::PersistentInventoryReservationIdentityPort>(
        ),
    );
    assert_eq!(
        TypeId::of::<crate::ports::InProcessInventoryReservationPort>(),
        TypeId::of::<crate::reservation_port_context::InProcessInventoryReservationPort>(),
    );
}

#[tokio::test]
async fn checkout_runtime_keeps_both_owner_admission_boundaries() {
    use rustok_api::{PortActor, PortContext};
    use std::{sync::Arc, time::Duration};
    use uuid::Uuid;
    let db = sea_orm::DatabaseConnection::default();
    let events = rustok_core::events::TransactionalEventBus::new(Arc::new(
        rustok_outbox_storage::OutboxTransport::new(db.clone()),
    ));
    let runtime = crate::InventoryCheckoutRuntime::in_process(
        crate::InventoryProductAvailabilityRuntime::embedded_native(db.clone()),
        db,
        events,
    );
    assert!(Arc::ptr_eq(
        &runtime.availability_port(),
        &runtime.clone().availability_port()
    ));
    assert!(Arc::ptr_eq(
        &runtime.reservation_port(),
        &runtime.clone().reservation_port()
    ));
    let context = PortContext::new(
        Uuid::new_v4().to_string(),
        PortActor::system(),
        "en",
        "checkout",
    )
    .with_deadline(Duration::from_secs(1));
    let read = runtime
        .availability_port()
        .check_availability(
            context.clone(),
            rustok_inventory_ports::InventoryAvailabilityRequest {
                variant_id: Uuid::new_v4(),
                channel_slug: None,
                requested_quantity: -1,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(read.code, "inventory.requested_quantity_negative");
    let write = runtime
        .reservation_port()
        .adopt_inventory_by_identity(
            context,
            rustok_inventory_ports::InventoryIdentityReservationAdoptionRequest {
                checkout_operation_id: Uuid::new_v4(),
                cart_id: Uuid::new_v4(),
                order_id: Uuid::new_v4(),
                items: vec![],
            },
        )
        .await
        .unwrap_err();
    assert_eq!(write.code, "port.idempotency_key_required");
}

#[tokio::test]
async fn identity_adoption_public_boundary_rejects_bad_admission_before_persistence() {
    use crate::in_process_inventory_reservation_identity_port;
    use rustok_api::{PortActor, PortContext};
    use rustok_inventory_ports::InventoryIdentityReservationAdoptionRequest;
    use std::time::Duration;
    let db = sea_orm::DatabaseConnection::default();
    let events = rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
        rustok_outbox_storage::OutboxTransport::new(db.clone()),
    ));
    let ports: [std::sync::Arc<dyn rustok_inventory_ports::InventoryReservationIdentityPort>; 4] = [
        in_process_inventory_reservation_identity_port(
            crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
            db.clone(),
            events.clone(),
        ),
        crate::ports::in_process_inventory_reservation_identity_port(
            crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
            db.clone(),
            events.clone(),
        ),
        std::sync::Arc::new(crate::PersistentInventoryReservationIdentityPort::new(
            crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
            db.clone(),
            events.clone(),
        )),
        std::sync::Arc::new(
            crate::ports::PersistentInventoryReservationIdentityPort::new(
                crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
                db,
                events,
            ),
        ),
    ];
    let request = InventoryIdentityReservationAdoptionRequest {
        checkout_operation_id: uuid::Uuid::new_v4(),
        cart_id: uuid::Uuid::new_v4(),
        order_id: uuid::Uuid::new_v4(),
        items: vec![],
    };
    let context = PortContext::new(
        uuid::Uuid::new_v4().to_string(),
        PortActor::system(),
        "en",
        "adoption-admission",
    );
    for port in ports {
        let error = port
            .adopt_inventory_by_identity(
                context.clone().with_deadline(Duration::from_secs(1)),
                request.clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "port.idempotency_key_required");
        for deadline_ms in [None, Some(0)] {
            let mut missing_deadline = context.clone().with_idempotency_key("same-adoption");
            missing_deadline.deadline_ms = deadline_ms;
            let error = port
                .adopt_inventory_by_identity(missing_deadline, request.clone())
                .await
                .unwrap_err();
            assert_eq!(error.code, "port.deadline_required");
            assert!(error.retryable);
        }
        let invalid_tenant = PortContext::new(
            "invalid-uuid",
            PortActor::system(),
            "en",
            "adoption-admission",
        )
        .with_idempotency_key("same-adoption")
        .with_deadline(Duration::from_secs(1));
        let error = port
            .adopt_inventory_by_identity(invalid_tenant, request.clone())
            .await
            .unwrap_err();
        assert_eq!(error.code, "inventory.context_invalid");
        // A valid public boundary reaches batch validation, still before the disconnected DB.
        let error = port
            .adopt_inventory_by_identity(
                context
                    .clone()
                    .with_idempotency_key("same-adoption")
                    .with_deadline(Duration::from_secs(1)),
                request.clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "inventory.adoption_batch_invalid");
    }
}
