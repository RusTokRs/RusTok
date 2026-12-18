mod m20260325_000101_create_order_tables;
mod m20260402_000102_add_order_channel_columns;
mod m20260405_000103_add_order_line_item_shipping_profiles;
mod m20260409_000104_add_order_line_item_seller_id;
mod m20260410_000105_create_order_adjustments;
mod m20260411_000106_add_order_tax_lines;
mod m20260411_000107_add_order_line_item_translations;
mod m20260412_000108_add_order_shipping_total;
mod m20260412_000109_add_order_tax_line_provider_id;
mod m20260524_000110_create_order_returns_table;
mod m20260529_000111_create_order_return_items_table;
mod m20260529_000112_create_order_changes_table;
mod m20260530_000113_add_order_return_resolution_columns;
mod m20260713_000114_enforce_order_money_integrity;
mod m20260713_000115_serialize_order_lifecycle;
mod m20260713_000116_enforce_checkout_operation_identity;
mod m20260721_000117_add_order_change_source_locale;
mod m20260722_000118_create_order_checkout_identities;
mod m20260722_000119_extend_order_checkout_identity_result;
mod m20260925_000120_add_order_line_fulfillment_requirement;
mod m20260925_000121_create_order_command_receipts;
mod m20261218_000122_normalize_sqlite_checkout_identity_uuids;

use rustok_core::{
    MigrationDependencyDescriptor, MigrationPhaseConstraint, MigrationSafetyClass,
    MigrationSafetyMetadata,
};
use sea_orm_migration::MigrationTrait;

pub const MODULE_SLUG: &str = "order";

const SQLITE_CHECKOUT_UUIDS: &str = "m20261218_000122_normalize_sqlite_checkout_identity_uuids";

#[derive(Debug, Default, Clone, Copy)]
pub struct OrderMigrationSource;

impl rustok_core::MigrationSource for OrderMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        vec![MigrationDependencyDescriptor::new(
            SQLITE_CHECKOUT_UUIDS,
            vec!["m20260722_000119_extend_order_checkout_identity_result"],
        )]
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        vec![MigrationSafetyMetadata::new(
            SQLITE_CHECKOUT_UUIDS,
            MigrationSafetyClass::MaintenanceOnly,
            MigrationPhaseConstraint::MaintenanceWindow,
        )]
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260325_000101_create_order_tables::Migration),
        Box::new(m20260402_000102_add_order_channel_columns::Migration),
        Box::new(m20260405_000103_add_order_line_item_shipping_profiles::Migration),
        Box::new(m20260409_000104_add_order_line_item_seller_id::Migration),
        Box::new(m20260410_000105_create_order_adjustments::Migration),
        Box::new(m20260411_000106_add_order_tax_lines::Migration),
        Box::new(m20260411_000107_add_order_line_item_translations::Migration),
        Box::new(m20260412_000108_add_order_shipping_total::Migration),
        Box::new(m20260412_000109_add_order_tax_line_provider_id::Migration),
        Box::new(m20260524_000110_create_order_returns_table::Migration),
        Box::new(m20260529_000111_create_order_return_items_table::Migration),
        Box::new(m20260529_000112_create_order_changes_table::Migration),
        Box::new(m20260530_000113_add_order_return_resolution_columns::Migration),
        Box::new(m20260713_000114_enforce_order_money_integrity::Migration),
        Box::new(m20260713_000115_serialize_order_lifecycle::Migration),
        Box::new(m20260713_000116_enforce_checkout_operation_identity::Migration),
        Box::new(m20260721_000117_add_order_change_source_locale::Migration),
        Box::new(m20260722_000118_create_order_checkout_identities::Migration),
        Box::new(m20260722_000119_extend_order_checkout_identity_result::Migration),
        Box::new(m20260925_000120_add_order_line_fulfillment_requirement::Migration),
        Box::new(m20260925_000121_create_order_command_receipts::Migration),
        Box::new(m20261218_000122_normalize_sqlite_checkout_identity_uuids::Migration),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::MigrationSource;

    #[test]
    fn schema_source_retains_the_order_journal() {
        let migration_steps = OrderMigrationSource.migrations();
        let names: Vec<_> = migration_steps.iter().map(|step| step.name()).collect();
        assert_eq!(MODULE_SLUG, "order");
        assert_eq!(names.len(), 22);
        assert_eq!(names[0], "m20260325_000101_create_order_tables");
        assert_eq!(names[20], "m20260925_000121_create_order_command_receipts");
        assert_eq!(names[21], SQLITE_CHECKOUT_UUIDS);
        let dependencies = OrderMigrationSource.migration_dependencies();
        assert_eq!(dependencies.len(), 1);
        assert_eq!(dependencies[0].migration, SQLITE_CHECKOUT_UUIDS);
        assert_eq!(
            dependencies[0].after,
            ["m20260722_000119_extend_order_checkout_identity_result"],
        );
        let safety = OrderMigrationSource.migration_safety_metadata();
        assert_eq!(safety.len(), 1);
        assert_eq!(safety[0].migration, SQLITE_CHECKOUT_UUIDS);
        assert_eq!(
            safety[0].phase_constraint,
            MigrationPhaseConstraint::MaintenanceWindow
        );
        assert!(!safety[0].allows_concurrent_writes);
    }
}
