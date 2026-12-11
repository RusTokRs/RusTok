mod m20260721_000010_create_notification_persistence;
mod m20260722_000011_create_notification_source_inbox;
mod m20260722_000012_add_candidate_processing;
mod m20260723_000013_add_outbox_intake_receipts;
mod m20260723_000014_add_outbox_intake_rejections;
mod m20260726_000015_populate_notification_group_keys;
mod m20260726_000016_add_notification_group_summary_index;
mod m20261204_000017_fix_notification_tenant_guard;
mod m20261206_000018_create_mention_email_enrollment;
mod m20261211_000019_create_fanout_cursor_history;
mod m20261211_000020_bind_mention_email_enrollment;
mod m20261211_000021_record_mention_email_reconciliation;

use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260721_000010_create_notification_persistence::Migration),
        Box::new(m20260722_000011_create_notification_source_inbox::Migration),
        Box::new(m20260722_000012_add_candidate_processing::Migration),
        Box::new(m20260723_000013_add_outbox_intake_receipts::Migration),
        Box::new(m20260723_000014_add_outbox_intake_rejections::Migration),
        Box::new(m20260726_000015_populate_notification_group_keys::Migration),
        Box::new(m20260726_000016_add_notification_group_summary_index::Migration),
        Box::new(m20261204_000017_fix_notification_tenant_guard::Migration),
        Box::new(m20261206_000018_create_mention_email_enrollment::Migration),
        Box::new(m20261211_000019_create_fanout_cursor_history::Migration),
        Box::new(m20261211_000020_bind_mention_email_enrollment::Migration),
        Box::new(m20261211_000021_record_mention_email_reconciliation::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20260721_000010_create_notification_persistence",
            vec!["m20250101_000002_create_users"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260722_000011_create_notification_source_inbox",
            vec!["m20260721_000010_create_notification_persistence"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260722_000012_add_candidate_processing",
            vec!["m20260722_000011_create_notification_source_inbox"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260723_000013_add_outbox_intake_receipts",
            vec!["m20260722_000012_add_candidate_processing"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260723_000014_add_outbox_intake_rejections",
            vec!["m20260723_000013_add_outbox_intake_receipts"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260726_000015_populate_notification_group_keys",
            vec!["m20260723_000014_add_outbox_intake_rejections"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260726_000016_add_notification_group_summary_index",
            vec!["m20260726_000015_populate_notification_group_keys"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261204_000017_fix_notification_tenant_guard",
            vec!["m20260726_000016_add_notification_group_summary_index"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261206_000018_create_mention_email_enrollment",
            vec!["m20261204_000017_fix_notification_tenant_guard"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000019_create_fanout_cursor_history",
            vec!["m20261206_000018_create_mention_email_enrollment"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000020_bind_mention_email_enrollment",
            vec!["m20261211_000019_create_fanout_cursor_history"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000021_record_mention_email_reconciliation",
            vec!["m20261211_000020_bind_mention_email_enrollment"],
        ),
    ]
}
