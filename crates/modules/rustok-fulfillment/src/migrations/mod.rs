mod m20260325_000105_create_fulfillment_tables;
mod m20260409_000106_add_fulfillment_items;
mod m20260409_000107_add_fulfillment_item_progress;
mod m20260411_000108_add_shipping_option_translations;
mod m20260713_000109_enforce_fulfillment_integrity;
mod m20260713_000110_serialize_fulfillment_progress;
mod m20260713_000111_create_provider_operation_journal;
mod m20260713_000112_commit_provider_operations_with_fulfillment;
mod m20260713_000113_allow_provider_execution_reconciliation;
mod m20260713_000114_defer_checkout_create_label_until_paid;
mod m20260713_000115_cleanup_cancelled_checkout_labels;
mod m20260713_000116_block_premature_label_operation_inserts;
mod m20260713_000117_enforce_checkout_fulfillment_identity;
mod m20260912_000118_add_shipping_option_translation_change_journal;
mod m20260925_000119_type_checkout_fulfillment_identity;
mod m20261003_000120_create_checkout_identity_anchor;
mod m20261101_000121_enforce_provider_effect_admission;
mod m20261209_000122_order_shipping_option_translation_change_commits;
mod m20261218_000123_bind_fulfillment_buyer_to_order;

use rustok_core::{
    MigrationDependencyDescriptor, MigrationPhaseConstraint, MigrationSafetyClass,
    MigrationSafetyMetadata,
};
use sea_orm_migration::MigrationTrait;

const BIND_FULFILLMENT_BUYER: &str = "m20261218_000123_bind_fulfillment_buyer_to_order";

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260325_000105_create_fulfillment_tables::Migration),
        Box::new(m20260409_000106_add_fulfillment_items::Migration),
        Box::new(m20260409_000107_add_fulfillment_item_progress::Migration),
        Box::new(m20260411_000108_add_shipping_option_translations::Migration),
        Box::new(m20260713_000109_enforce_fulfillment_integrity::Migration),
        Box::new(m20260713_000110_serialize_fulfillment_progress::Migration),
        Box::new(m20260713_000111_create_provider_operation_journal::Migration),
        Box::new(m20260713_000112_commit_provider_operations_with_fulfillment::Migration),
        Box::new(m20260713_000113_allow_provider_execution_reconciliation::Migration),
        Box::new(m20260713_000114_defer_checkout_create_label_until_paid::Migration),
        Box::new(m20260713_000115_cleanup_cancelled_checkout_labels::Migration),
        Box::new(m20260713_000116_block_premature_label_operation_inserts::Migration),
        Box::new(m20260713_000117_enforce_checkout_fulfillment_identity::Migration),
        Box::new(m20260912_000118_add_shipping_option_translation_change_journal::Migration),
        Box::new(m20260925_000119_type_checkout_fulfillment_identity::Migration),
        Box::new(m20261003_000120_create_checkout_identity_anchor::Migration),
        Box::new(m20261101_000121_enforce_provider_effect_admission::Migration),
        Box::new(m20261209_000122_order_shipping_option_translation_change_commits::Migration),
        Box::new(m20261218_000123_bind_fulfillment_buyer_to_order::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            BIND_FULFILLMENT_BUYER,
            vec!["m20260713_000109_enforce_fulfillment_integrity"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261209_000122_order_shipping_option_translation_change_commits",
            vec!["m20260912_000118_add_shipping_option_translation_change_journal"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261101_000121_enforce_provider_effect_admission",
            vec!["m20261003_000120_create_checkout_identity_anchor"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000109_enforce_fulfillment_integrity",
            vec![
                "m20260325_000101_create_order_tables",
                "m20260325_000103_create_customers_table",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000114_defer_checkout_create_label_until_paid",
            vec![
                "m20260713_000113_allow_provider_execution_reconciliation",
                "m20260713_000115_serialize_order_lifecycle",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000115_cleanup_cancelled_checkout_labels",
            vec!["m20260713_000114_defer_checkout_create_label_until_paid"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000116_block_premature_label_operation_inserts",
            vec!["m20260713_000115_cleanup_cancelled_checkout_labels"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000117_enforce_checkout_fulfillment_identity",
            vec!["m20260713_000116_block_premature_label_operation_inserts"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260925_000119_type_checkout_fulfillment_identity",
            vec!["m20260713_000117_enforce_checkout_fulfillment_identity"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261003_000120_create_checkout_identity_anchor",
            vec!["m20260925_000119_type_checkout_fulfillment_identity"],
        ),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "fulfillment";

/// Historical schema contribution without loading the runtime.
pub struct FulfillmentMigrationSource;

impl rustok_core::MigrationSource for FulfillmentMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        self::migration_dependencies()
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        vec![MigrationSafetyMetadata::new(
            BIND_FULFILLMENT_BUYER,
            MigrationSafetyClass::MaintenanceOnly,
            MigrationPhaseConstraint::MaintenanceWindow,
        )]
    }
}
