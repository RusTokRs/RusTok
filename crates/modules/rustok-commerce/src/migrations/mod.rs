mod shared;

mod m20250130_000017_create_commerce_collections;
mod m20250130_000018_create_commerce_categories;
mod m20260316_000005_create_order_field_definitions;
mod m20260402_000001_create_shipping_profiles;
mod m20260405_000003_add_is_localized_to_order_field_definitions;
mod m20260411_000004_add_shipping_profile_translations;
mod m20260713_000005_reserve_inventory_on_order_confirmation;
mod m20260713_000006_consume_inventory_on_order_delivery;
mod m20260713_000007_consume_inventory_on_fulfillment_shipping;
mod m20260713_000008_require_fulfillment_before_order_delivery;
mod m20260713_000009_create_checkout_operations;
mod m20260713_000010_create_checkout_inventory_reservations;
mod m20260713_000011_enforce_checkout_inventory_reservation_quantity;
mod m20260713_000012_adopt_checkout_inventory_into_order_lines;
mod m20260713_000013_cutover_checkout_inventory_lifecycle;
mod m20260713_000014_create_checkout_order_plans;
mod m20260713_000015_bind_checkout_payment_collections;
mod m20260713_000016_block_provider_execution_during_checkout_compensation;
mod m20260713_000017_classify_checkout_reconciliation;
mod m20260716_000003_add_order_field_cache_generation_trigger;
mod m20260716_000004_create_return_completion_operations;
mod m20260716_000005_enforce_return_completion_resolution_identity;
mod m20260716_000006_create_return_completion_commands;
#[cfg(feature = "marketplace-financial-migrations")]
mod m20260721_000001_create_checkout_marketplace_economics_checkpoints;
#[cfg(feature = "marketplace-financial-migrations")]
mod m20260721_000002_create_marketplace_financial_operations;
#[cfg(feature = "marketplace-financial-migrations")]
mod m20260721_000003_create_marketplace_paid_event_inbox;
#[cfg(feature = "marketplace-financial-migrations")]
mod m20260721_000004_create_marketplace_reversal_event_inbox;
#[cfg(feature = "marketplace-financial-migrations")]
mod m20260721_000005_enforce_marketplace_reversal_event_mysql_integrity;
#[cfg(feature = "marketplace-financial-migrations")]
mod m20260721_000006_create_marketplace_reversal_adaptation_failures;
mod m20260721_000007_align_language_agnostic_locale_contract;
mod m20260909_000008_add_collection_translation_change_journal;
mod m20260930_000009_harden_return_completion_operation_identity;
mod m20261007_000010_move_checkout_operation_guards_to_rust;
mod m20261007_000011_create_checkout_reconciliation_actions;
mod m20261007_000012_add_checkout_operation_admission;
mod m20261007_000013_drop_provider_execution_checkout_guard;
mod m20261007_000014_add_checkout_operation_admin_list_index;
mod m20261007_000015_drop_payment_collection_binding_trigger;
mod m20261021_000001_drop_fulfillment_shipping_stock_trigger;

mod m20261218_000001_scope_checkout_inventory_cancellation_triggers;
mod m20261218_000002_checkout_inventory_retirement_checkpoint;
mod m20261218_000003_fence_compensating_inventory_cancellation;
mod m20261224_000001_enforce_collection_membership_tenant;

use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;

pub const MODULE_SLUG: &str = "commerce";

#[derive(Debug, Default, Clone, Copy)]
pub struct CommerceMigrationSource;

impl rustok_core::MigrationSource for CommerceMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migration_dependencies()
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    let mut migrations: Vec<Box<dyn MigrationTrait>> = vec![
        Box::new(m20250130_000017_create_commerce_collections::Migration),
        Box::new(m20250130_000018_create_commerce_categories::Migration),
        Box::new(m20260316_000005_create_order_field_definitions::Migration),
        Box::new(m20260402_000001_create_shipping_profiles::Migration),
        Box::new(m20260405_000003_add_is_localized_to_order_field_definitions::Migration),
        Box::new(m20260411_000004_add_shipping_profile_translations::Migration),
        Box::new(m20260713_000005_reserve_inventory_on_order_confirmation::Migration),
        Box::new(m20260713_000006_consume_inventory_on_order_delivery::Migration),
        Box::new(m20260713_000007_consume_inventory_on_fulfillment_shipping::Migration),
        Box::new(m20260713_000008_require_fulfillment_before_order_delivery::Migration),
        Box::new(m20260713_000009_create_checkout_operations::Migration),
        Box::new(m20260713_000010_create_checkout_inventory_reservations::Migration),
        Box::new(m20260713_000011_enforce_checkout_inventory_reservation_quantity::Migration),
        Box::new(m20260713_000012_adopt_checkout_inventory_into_order_lines::Migration),
        Box::new(m20260713_000013_cutover_checkout_inventory_lifecycle::Migration),
        Box::new(m20260713_000014_create_checkout_order_plans::Migration),
        Box::new(m20260713_000015_bind_checkout_payment_collections::Migration),
        Box::new(m20260713_000016_block_provider_execution_during_checkout_compensation::Migration),
        Box::new(m20260713_000017_classify_checkout_reconciliation::Migration),
        Box::new(m20260716_000003_add_order_field_cache_generation_trigger::Migration),
        Box::new(m20260716_000004_create_return_completion_operations::Migration),
        Box::new(m20260716_000005_enforce_return_completion_resolution_identity::Migration),
        Box::new(m20260716_000006_create_return_completion_commands::Migration),
    ];

    #[cfg(feature = "marketplace-financial-migrations")]
    migrations.extend(vec![
        Box::new(m20260721_000001_create_checkout_marketplace_economics_checkpoints::Migration)
            as Box<dyn MigrationTrait>,
        Box::new(m20260721_000002_create_marketplace_financial_operations::Migration),
        Box::new(m20260721_000003_create_marketplace_paid_event_inbox::Migration),
        Box::new(m20260721_000004_create_marketplace_reversal_event_inbox::Migration),
        Box::new(m20260721_000005_enforce_marketplace_reversal_event_mysql_integrity::Migration),
        Box::new(m20260721_000006_create_marketplace_reversal_adaptation_failures::Migration),
    ]);

    migrations.push(Box::new(
        m20260721_000007_align_language_agnostic_locale_contract::Migration,
    ));
    migrations.push(Box::new(
        m20260909_000008_add_collection_translation_change_journal::Migration,
    ));
    migrations.push(Box::new(
        m20260930_000009_harden_return_completion_operation_identity::Migration,
    ));
    migrations.push(Box::new(
        m20261007_000010_move_checkout_operation_guards_to_rust::Migration,
    ));
    migrations.push(Box::new(
        m20261007_000011_create_checkout_reconciliation_actions::Migration,
    ));
    migrations.push(Box::new(
        m20261007_000012_add_checkout_operation_admission::Migration,
    ));
    migrations.push(Box::new(
        m20261007_000013_drop_provider_execution_checkout_guard::Migration,
    ));
    migrations.push(Box::new(
        m20261007_000014_add_checkout_operation_admin_list_index::Migration,
    ));
    migrations.push(Box::new(
        m20261007_000015_drop_payment_collection_binding_trigger::Migration,
    ));
    migrations.push(Box::new(
        m20261021_000001_drop_fulfillment_shipping_stock_trigger::Migration,
    ));
    migrations.push(Box::new(
        m20261218_000001_scope_checkout_inventory_cancellation_triggers::Migration,
    ));
    migrations.push(Box::new(
        m20261218_000002_checkout_inventory_retirement_checkpoint::Migration,
    ));
    migrations.push(Box::new(
        m20261218_000003_fence_compensating_inventory_cancellation::Migration,
    ));
    migrations.push(Box::new(
        m20261224_000001_enforce_collection_membership_tenant::Migration,
    ));
    migrations
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    let mut dependencies = vec![
        MigrationDependencyDescriptor::new(
            "m20250130_000017_create_commerce_collections",
            vec!["m20250130_000012_create_commerce_products"],
        ),
        MigrationDependencyDescriptor::new(
            "m20250130_000018_create_commerce_categories",
            vec!["m20250130_000012_create_commerce_products"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000005_reserve_inventory_on_order_confirmation",
            vec![
                "m20260713_000018_enforce_inventory_state_invariants",
                "m20260713_000114_enforce_order_money_integrity",
                "m20260713_000115_serialize_order_lifecycle",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000006_consume_inventory_on_order_delivery",
            vec!["m20260713_000005_reserve_inventory_on_order_confirmation"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000007_consume_inventory_on_fulfillment_shipping",
            vec![
                "m20260713_000005_reserve_inventory_on_order_confirmation",
                "m20260713_000110_serialize_fulfillment_progress",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000008_require_fulfillment_before_order_delivery",
            vec![
                "m20260713_000006_consume_inventory_on_order_delivery",
                "m20260713_000110_serialize_fulfillment_progress",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000009_create_checkout_operations",
            vec![
                "m20261029_000101_create_cart_schema",
                "m20260325_000101_create_order_tables",
                "m20260325_000104_create_payment_tables",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000010_create_checkout_inventory_reservations",
            vec![
                "m20260713_000009_create_checkout_operations",
                "m20260713_000018_enforce_inventory_state_invariants",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000011_enforce_checkout_inventory_reservation_quantity",
            vec!["m20260713_000010_create_checkout_inventory_reservations"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000012_adopt_checkout_inventory_into_order_lines",
            vec![
                "m20260713_000011_enforce_checkout_inventory_reservation_quantity",
                "m20260325_000101_create_order_tables",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000013_cutover_checkout_inventory_lifecycle",
            vec![
                "m20260713_000012_adopt_checkout_inventory_into_order_lines",
                "m20260713_000116_enforce_checkout_operation_identity",
                "m20260713_000110_serialize_fulfillment_progress",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000014_create_checkout_order_plans",
            vec!["m20260713_000013_cutover_checkout_inventory_lifecycle"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000015_bind_checkout_payment_collections",
            vec![
                "m20260713_000014_create_checkout_order_plans",
                "m20260325_000104_create_payment_tables",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000016_block_provider_execution_during_checkout_compensation",
            vec![
                "m20260713_000015_bind_checkout_payment_collections",
                "m20260713_000110_create_provider_operation_journal",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000017_classify_checkout_reconciliation",
            vec!["m20260713_000016_block_provider_execution_during_checkout_compensation"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260716_000003_add_order_field_cache_generation_trigger",
            vec!["m20260716_000000_create_field_definition_cache_generation"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260716_000004_create_return_completion_operations",
            vec![
                "m20260530_000113_add_order_return_resolution_columns",
                "m20260529_000112_create_order_changes_table",
                "m20260714_000119_require_refund_creation_identity",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260716_000005_enforce_return_completion_resolution_identity",
            vec!["m20260716_000004_create_return_completion_operations"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260716_000006_create_return_completion_commands",
            vec!["m20260716_000005_enforce_return_completion_resolution_identity"],
        ),
    ];

    #[cfg(feature = "marketplace-financial-migrations")]
    dependencies.extend(vec![
        MigrationDependencyDescriptor::new(
            "m20260721_000001_create_checkout_marketplace_economics_checkpoints",
            vec![
                "m20260713_000014_create_checkout_order_plans",
                "m20260718_000001_create_marketplace_order_allocations",
                "m20260718_000001_create_marketplace_commission",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260721_000002_create_marketplace_financial_operations",
            vec![
                "m20260721_000001_create_checkout_marketplace_economics_checkpoints",
                "m20260719_000001_create_marketplace_ledger",
                "m20260713_000015_bind_checkout_payment_collections",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260721_000003_create_marketplace_paid_event_inbox",
            vec![
                "m20260721_000002_create_marketplace_financial_operations",
                "m20260714_000117_lock_provider_event_normalized_facts",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260721_000004_create_marketplace_reversal_event_inbox",
            vec![
                "m20260721_000003_create_marketplace_paid_event_inbox",
                "m20260721_000002_add_reversals_and_seller_balances",
                "m20260714_000117_lock_provider_event_normalized_facts",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260721_000005_enforce_marketplace_reversal_event_mysql_integrity",
            vec!["m20260721_000004_create_marketplace_reversal_event_inbox"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260721_000006_create_marketplace_reversal_adaptation_failures",
            vec![
                "m20260721_000005_enforce_marketplace_reversal_event_mysql_integrity",
                "m20260714_000117_lock_provider_event_normalized_facts",
            ],
        ),
    ]);

    dependencies.push(MigrationDependencyDescriptor::new(
        "m20260721_000007_align_language_agnostic_locale_contract",
        vec![
            "m20250130_000017_create_commerce_collections",
            "m20250130_000018_create_commerce_categories",
        ],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20260909_000008_add_collection_translation_change_journal",
        vec!["m20260721_000007_align_language_agnostic_locale_contract"],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20260930_000009_harden_return_completion_operation_identity",
        vec!["m20260716_000006_create_return_completion_commands"],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261007_000010_move_checkout_operation_guards_to_rust",
        vec!["m20260713_000017_classify_checkout_reconciliation"],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261007_000011_create_checkout_reconciliation_actions",
        vec!["m20261007_000010_move_checkout_operation_guards_to_rust"],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261007_000012_add_checkout_operation_admission",
        vec!["m20261007_000011_create_checkout_reconciliation_actions"],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261007_000013_drop_provider_execution_checkout_guard",
        vec!["m20261007_000012_add_checkout_operation_admission"],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261007_000014_add_checkout_operation_admin_list_index",
        vec!["m20260713_000009_create_checkout_operations"],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261007_000015_drop_payment_collection_binding_trigger",
        vec![
            "m20261007_000014_add_checkout_operation_admin_list_index",
            "m20260713_000015_bind_checkout_payment_collections",
        ],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261021_000001_drop_fulfillment_shipping_stock_trigger",
        vec!["m20260713_000007_consume_inventory_on_fulfillment_shipping"],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261218_000001_scope_checkout_inventory_cancellation_triggers",
        vec![
            "m20260713_000013_cutover_checkout_inventory_lifecycle",
            "m20261007_000012_add_checkout_operation_admission",
        ],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261218_000002_checkout_inventory_retirement_checkpoint",
        vec![
            "m20260713_000012_adopt_checkout_inventory_into_order_lines",
            "m20261218_000031_create_inventory_reservation_identities",
        ],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261218_000003_fence_compensating_inventory_cancellation",
        vec![
            "m20261218_000001_scope_checkout_inventory_cancellation_triggers",
            "m20261218_000002_checkout_inventory_retirement_checkpoint",
        ],
    ));
    dependencies.push(MigrationDependencyDescriptor::new(
        "m20261224_000001_enforce_collection_membership_tenant",
        vec![
            "m20250130_000017_create_commerce_collections",
            "m20261017_000036_add_sqlite_tenant_identity_keys",
        ],
    ));
    dependencies
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::MigrationSource;

    #[test]
    fn schema_source_preserves_marketplace_profile_and_dependency_ordering() {
        let migration_steps = CommerceMigrationSource.migrations();
        let names: Vec<_> = migration_steps.iter().map(|step| step.name()).collect();
        assert_eq!(MODULE_SLUG, "commerce");
        assert_eq!(
            names.len(),
            if cfg!(feature = "marketplace-financial-migrations") {
                43
            } else {
                37
            }
        );
        assert_eq!(
            names.contains(&"m20260721_000001_create_checkout_marketplace_economics_checkpoints"),
            cfg!(feature = "marketplace-financial-migrations")
        );
        let dependencies = CommerceMigrationSource.migration_dependencies();
        assert!(dependencies.iter().any(|edge| {
            edge.migration == "m20261224_000001_enforce_collection_membership_tenant"
                && edge
                    .after
                    .contains(&"m20261017_000036_add_sqlite_tenant_identity_keys")
        }));
        assert!(dependencies.iter().any(|edge| {
            edge.migration == "m20260713_000009_create_checkout_operations"
                && edge.after.contains(&"m20260325_000101_create_order_tables")
        }));
        assert_eq!(
            dependencies.iter().any(|edge| {
                edge.migration
                    == "m20260721_000001_create_checkout_marketplace_economics_checkpoints"
            }),
            cfg!(feature = "marketplace-financial-migrations")
        );
    }
}
