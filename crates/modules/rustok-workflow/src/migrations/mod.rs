mod m20260316_000006_create_workflows;
mod m20260316_000007_alter_workflows_add_failure_tracking;
mod m20260627_000008_add_event_execution_idempotency;
mod m20261123_000009_add_durable_cron;

mod m20261222_000010_add_workflow_continuations;

use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260316_000006_create_workflows::Migration),
        Box::new(m20260316_000007_alter_workflows_add_failure_tracking::Migration),
        Box::new(m20260627_000008_add_event_execution_idempotency::Migration),
        Box::new(m20261123_000009_add_durable_cron::Migration),
        Box::new(m20261222_000010_add_workflow_continuations::Migration),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "workflow";

/// Historical schema contribution without loading the runtime.
pub struct WorkflowMigrationSource;

impl rustok_core::MigrationSource for WorkflowMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }
}
