//! Explicit composition for native Inventory tests; production consumers never construct Product.
pub fn transaction() -> rustok_inventory::InventoryProductAvailabilityRuntime {
    rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
        rustok_product::in_process_product_variant_inventory_transaction_port(),
    )
}

pub fn availability(
    db: &sea_orm::DatabaseConnection,
) -> rustok_inventory::InventoryProductAvailabilityRuntime {
    rustok_inventory::InventoryProductAvailabilityRuntime::from_native_ports(
        rustok_product::in_process_product_inventory_reference_ports(db),
    )
}
