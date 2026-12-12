mod m20260325_000104_create_payment_tables;
mod m20260416_000105_create_refunds_table;
mod m20260713_000106_enforce_payment_lifecycle_uniqueness;
mod m20260713_000107_enforce_refund_capacity;
mod m20260713_000108_enforce_payment_state_invariants;
mod m20260713_000109_serialize_payment_lifecycle;
mod m20260713_000110_create_provider_operation_journal;
mod m20260713_000111_enforce_provider_operation_lifecycle;
mod m20260713_000112_claim_provider_operation_execution;
mod m20260713_000113_lock_collection_order_binding;
mod m20260714_000114_create_provider_event_inbox;
mod m20260714_000115_enforce_provider_event_inbox;
mod m20260714_000116_allow_provider_event_replay;
mod m20260714_000117_lock_provider_event_normalized_facts;
mod m20260714_000118_enforce_refund_creation_identity;
mod m20260714_000119_require_refund_creation_identity;
mod m20260714_000120_allow_uncertain_provider_outcomes;
mod m20261005_000121_enforce_provider_operation_ownership;
mod m20261007_000122_add_provider_operation_admission;

use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260325_000104_create_payment_tables::Migration),
        Box::new(m20260416_000105_create_refunds_table::Migration),
        Box::new(m20260713_000106_enforce_payment_lifecycle_uniqueness::Migration),
        Box::new(m20260713_000107_enforce_refund_capacity::Migration),
        Box::new(m20260713_000108_enforce_payment_state_invariants::Migration),
        Box::new(m20260713_000109_serialize_payment_lifecycle::Migration),
        Box::new(m20260713_000110_create_provider_operation_journal::Migration),
        Box::new(m20260713_000111_enforce_provider_operation_lifecycle::Migration),
        Box::new(m20260713_000112_claim_provider_operation_execution::Migration),
        Box::new(m20260713_000113_lock_collection_order_binding::Migration),
        Box::new(m20260714_000114_create_provider_event_inbox::Migration),
        Box::new(m20260714_000115_enforce_provider_event_inbox::Migration),
        Box::new(m20260714_000116_allow_provider_event_replay::Migration),
        Box::new(m20260714_000117_lock_provider_event_normalized_facts::Migration),
        Box::new(m20260714_000118_enforce_refund_creation_identity::Migration),
        Box::new(m20260714_000119_require_refund_creation_identity::Migration),
        Box::new(m20260714_000120_allow_uncertain_provider_outcomes::Migration),
        Box::new(m20261005_000121_enforce_provider_operation_ownership::Migration),
        Box::new(m20261007_000122_add_provider_operation_admission::Migration),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "payment";

/// Historical schema contribution without loading the runtime.
pub struct PaymentMigrationSource;

impl rustok_core::MigrationSource for PaymentMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }
}
