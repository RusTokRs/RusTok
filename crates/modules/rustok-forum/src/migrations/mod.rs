mod m20260316_000004_create_topic_field_definitions;
mod m20260328_000001_create_forum_tables;
mod m20260329_000001_create_forum_solutions;
mod m20260329_000002_create_forum_votes;
mod m20260329_000003_create_forum_subscriptions;
mod m20260329_000004_create_forum_user_stats;
mod m20260329_000005_create_forum_topic_tags;
mod m20260330_000001_drop_forum_topic_legacy_tags_column;
mod m20260405_000001_add_metadata_to_forum_topics;
mod m20260712_000001_enforce_forum_core_tenant_integrity;
mod m20260712_000002_add_tenant_to_forum_children;
mod m20260712_000003_enforce_forum_relation_tenant_integrity;
mod m20260712_000004_enforce_forum_status_lifecycle;
mod m20260712_000005_enforce_forum_category_tree;
mod m20260712_000006_serialize_forum_counter_mutations;
mod m20260713_000007_enforce_forum_reply_publication;
mod m20260713_000008_enforce_forum_reply_positions;
mod m20260713_000009_add_forum_soft_delete_revisions;
mod m20260713_000010_harden_forum_wave_invariants;
mod m20260713_000011_add_forum_domain_events;
mod m20260713_000012_add_forum_read_model_indexes;
mod m20260713_000013_add_forum_subscription_levels;
mod m20260716_000004_add_topic_field_cache_generation_trigger;
mod m20260721_000001_enforce_forum_category_depth;
mod m20260721_000002_add_forum_category_topic_policy;
mod m20260721_000003_add_forum_category_subtree_lifecycle;
mod m20260722_000004_add_forum_mention_quote_relations;
mod m20260722_000005_seed_forum_relation_revisions;
mod m20260724_000001_add_forum_topic_read_states;
mod m20260724_000002_add_forum_category_visibility_policy;
mod m20260725_000001_add_forum_category_audience_policy;
mod m20260725_000002_add_forum_topic_audience_policy;
mod m20260727_000001_add_forum_category_topic_create_audience;
mod m20260728_000001_add_forum_category_reply_create_audience;
mod m20260728_000002_add_forum_topic_reply_create_audience;
mod m20260728_000003_add_forum_category_moderation_audience;
mod m20260728_000004_add_forum_user_trust_state;
mod m20260728_000005_add_forum_approved_posts_indexes;
mod m20260728_000006_add_forum_create_window_indexes;
mod m20260731_000007_add_forum_projection_revision_ledger;
mod m20260731_000008_harden_forum_projection_revision_counter;
mod m20260801_000009_add_forum_topic_move_operations;
mod m20260801_000010_add_forum_topic_merge_operations;
mod m20260801_000011_add_forum_topic_merge_subscription_reconciliations;
mod m20260801_000012_add_forum_topic_merge_read_state_reconciliations;
mod m20260803_000013_add_forum_topic_merge_tag_reconciliations;
mod m20260803_000014_add_forum_topic_merge_vote_reconciliations;
mod m20260803_000015_add_forum_topic_merge_audience_reconciliations;
mod m20260803_000016_add_forum_topic_merge_solution_policy;
mod m20260803_000017_add_forum_topic_canonical_resolution;
mod m20260803_000018_add_forum_topic_merge_solution_resolution;
mod m20260803_000019_allow_cross_category_topic_merge_redirect_edges;
mod m20260803_000020_add_forum_topic_split_operations;
mod m20260804_000021_add_forum_topic_fork_operations;
mod m20260804_000022_add_forum_reply_range_move_operations;
mod m20260804_000023_advance_forum_reply_range_move_positions;
mod m20260805_000024_add_forum_topic_route_aliases;
mod m20260806_000025_add_forum_topic_route_tombstone_visibility;
mod m20260806_000026_add_forum_category_route_aliases;
mod m20260807_000027_add_forum_moderation_subject_revisions;
mod m20260820_000028_add_forum_category_translation_changes;
mod m20260823_000029_add_forum_taxonomy_category_binding;
mod m20260823_000030_backfill_forum_categories_to_taxonomy;
mod m20260824_000031_retire_forum_category_legacy_storage;
mod m20260916_000032_clean_forum_category_canonical_taxonomy;
mod m20260920_000033_lock_topic_during_reply_creation;
mod m20260921_000034_add_forum_topic_restore_snapshots;
mod m20260921_000035_add_forum_reply_restore_snapshots;
mod m20260924_000036_add_forum_attachment_relations;
mod m20261008_000037_create_forum_topic_routes;
mod m20261009_000038_allow_pending_forum_topic_status;
mod m20261017_000039_add_forum_top_feed_indexes;
mod m20261102_000040_remove_forum_auto_subscribe_triggers;
mod m20261107_000041_enforce_forum_soft_delete_consistency;
mod m20261109_000042_add_delete_snapshot_reason;
mod m20261109_000043_enforce_archived_locked_invariant;
mod m20261109_000044_allow_pending_topic_snapshots;
mod m20261110_000045_reconcile_archived_counters;
mod m20261126_000046_reconcile_reply_publication_counters;
mod m20261126_000047_allow_topic_solution_snapshot_replay;
mod m20261203_000048_retire_forum_outbox_reply_guard;
mod m20261209_000049_version_forum_route_delete_visibility;
mod m20261209_000050_allow_archived_subscription_clear;
mod m20261223_000051_add_forum_topic_cover_role;
mod m20261225_000052_repair_forum_relation_revision_copy_aliases;

use rustok_core::migrations::{
    MigrationPhaseConstraint, MigrationSafetyClass, MigrationSafetyMetadata,
};
use rustok_core::{MigrationDependencyDescriptor, MigrationSource};
use sea_orm::{ConnectionTrait, DbBackend, DbErr};
use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260316_000004_create_topic_field_definitions::Migration),
        Box::new(m20260328_000001_create_forum_tables::Migration),
        Box::new(m20260329_000001_create_forum_solutions::Migration),
        Box::new(m20260329_000002_create_forum_votes::Migration),
        Box::new(m20260329_000003_create_forum_subscriptions::Migration),
        Box::new(m20260329_000004_create_forum_user_stats::Migration),
        Box::new(m20260329_000005_create_forum_topic_tags::Migration),
        Box::new(m20260330_000001_drop_forum_topic_legacy_tags_column::Migration),
        Box::new(m20260405_000001_add_metadata_to_forum_topics::Migration),
        Box::new(m20260712_000001_enforce_forum_core_tenant_integrity::Migration),
        Box::new(m20260712_000002_add_tenant_to_forum_children::Migration),
        Box::new(m20260712_000003_enforce_forum_relation_tenant_integrity::Migration),
        Box::new(m20260712_000004_enforce_forum_status_lifecycle::Migration),
        Box::new(m20260712_000005_enforce_forum_category_tree::Migration),
        Box::new(m20260712_000006_serialize_forum_counter_mutations::Migration),
        Box::new(m20260713_000007_enforce_forum_reply_publication::Migration),
        Box::new(m20260713_000008_enforce_forum_reply_positions::Migration),
        Box::new(m20260713_000009_add_forum_soft_delete_revisions::Migration),
        Box::new(m20260713_000010_harden_forum_wave_invariants::Migration),
        Box::new(m20260713_000011_add_forum_domain_events::Migration),
        Box::new(m20260713_000012_add_forum_read_model_indexes::Migration),
        Box::new(m20260713_000013_add_forum_subscription_levels::Migration),
        Box::new(m20260716_000004_add_topic_field_cache_generation_trigger::Migration),
        Box::new(m20260721_000001_enforce_forum_category_depth::Migration),
        Box::new(m20260721_000002_add_forum_category_topic_policy::Migration),
        Box::new(m20260721_000003_add_forum_category_subtree_lifecycle::Migration),
        Box::new(m20260722_000004_add_forum_mention_quote_relations::Migration),
        Box::new(m20260722_000005_seed_forum_relation_revisions::Migration),
        Box::new(m20260724_000001_add_forum_topic_read_states::Migration),
        Box::new(m20260724_000002_add_forum_category_visibility_policy::Migration),
        Box::new(m20260725_000001_add_forum_category_audience_policy::Migration),
        Box::new(m20260725_000002_add_forum_topic_audience_policy::Migration),
        Box::new(m20260727_000001_add_forum_category_topic_create_audience::Migration),
        Box::new(m20260728_000001_add_forum_category_reply_create_audience::Migration),
        Box::new(m20260728_000002_add_forum_topic_reply_create_audience::Migration),
        Box::new(m20260728_000003_add_forum_category_moderation_audience::Migration),
        Box::new(m20260728_000004_add_forum_user_trust_state::Migration),
        Box::new(m20260728_000005_add_forum_approved_posts_indexes::Migration),
        Box::new(m20260728_000006_add_forum_create_window_indexes::Migration),
        Box::new(m20260731_000007_add_forum_projection_revision_ledger::Migration),
        Box::new(m20260731_000008_harden_forum_projection_revision_counter::Migration),
        Box::new(m20260801_000009_add_forum_topic_move_operations::Migration),
        Box::new(m20260801_000010_add_forum_topic_merge_operations::Migration),
        Box::new(m20260801_000011_add_forum_topic_merge_subscription_reconciliations::Migration),
        Box::new(m20260801_000012_add_forum_topic_merge_read_state_reconciliations::Migration),
        Box::new(m20260803_000013_add_forum_topic_merge_tag_reconciliations::Migration),
        Box::new(m20260803_000014_add_forum_topic_merge_vote_reconciliations::Migration),
        Box::new(m20260803_000015_add_forum_topic_merge_audience_reconciliations::Migration),
        Box::new(m20260803_000016_add_forum_topic_merge_solution_policy::Migration),
        Box::new(m20260803_000017_add_forum_topic_canonical_resolution::Migration),
        Box::new(m20260803_000018_add_forum_topic_merge_solution_resolution::Migration),
        Box::new(m20260803_000019_allow_cross_category_topic_merge_redirect_edges::Migration),
        Box::new(m20260803_000020_add_forum_topic_split_operations::Migration),
        Box::new(m20260804_000021_add_forum_topic_fork_operations::Migration),
        Box::new(m20260804_000022_add_forum_reply_range_move_operations::Migration),
        Box::new(m20260804_000023_advance_forum_reply_range_move_positions::Migration),
        Box::new(m20260805_000024_add_forum_topic_route_aliases::Migration),
        Box::new(m20260806_000025_add_forum_topic_route_tombstone_visibility::Migration),
        Box::new(m20260806_000026_add_forum_category_route_aliases::Migration),
        Box::new(m20260807_000027_add_forum_moderation_subject_revisions::Migration),
        Box::new(m20260820_000028_add_forum_category_translation_changes::Migration),
        Box::new(m20260823_000029_add_forum_taxonomy_category_binding::Migration),
        Box::new(m20260823_000030_backfill_forum_categories_to_taxonomy::Migration),
        Box::new(m20260824_000031_retire_forum_category_legacy_storage::Migration),
        Box::new(m20260916_000032_clean_forum_category_canonical_taxonomy::Migration),
        Box::new(m20260920_000033_lock_topic_during_reply_creation::Migration),
        Box::new(m20260921_000034_add_forum_topic_restore_snapshots::Migration),
        Box::new(m20260921_000035_add_forum_reply_restore_snapshots::Migration),
        Box::new(m20260924_000036_add_forum_attachment_relations::Migration),
        Box::new(m20261008_000037_create_forum_topic_routes::Migration),
        Box::new(m20261009_000038_allow_pending_forum_topic_status::Migration),
        Box::new(m20261017_000039_add_forum_top_feed_indexes::Migration),
        Box::new(m20261102_000040_remove_forum_auto_subscribe_triggers::Migration),
        Box::new(m20261107_000041_enforce_forum_soft_delete_consistency::Migration),
        Box::new(m20261109_000042_add_delete_snapshot_reason::Migration),
        Box::new(m20261109_000043_enforce_archived_locked_invariant::Migration),
        Box::new(m20261109_000044_allow_pending_topic_snapshots::Migration),
        Box::new(m20261110_000045_reconcile_archived_counters::Migration),
        Box::new(m20261126_000046_reconcile_reply_publication_counters::Migration),
        Box::new(m20261126_000047_allow_topic_solution_snapshot_replay::Migration),
        Box::new(m20261203_000048_retire_forum_outbox_reply_guard::Migration),
        Box::new(m20261209_000049_version_forum_route_delete_visibility::Migration),
        Box::new(m20261209_000050_allow_archived_subscription_clear::Migration),
        Box::new(m20261223_000051_add_forum_topic_cover_role::Migration),
        Box::new(m20261225_000052_repair_forum_relation_revision_copy_aliases::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20261225_000052_repair_forum_relation_revision_copy_aliases",
            vec!["m20260722_000005_seed_forum_relation_revisions"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261223_000051_add_forum_topic_cover_role",
            vec!["m20260924_000036_add_forum_attachment_relations"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261209_000050_allow_archived_subscription_clear",
            vec!["m20260801_000011_add_forum_topic_merge_subscription_reconciliations"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261209_000049_version_forum_route_delete_visibility",
            vec!["m20260806_000025_add_forum_topic_route_tombstone_visibility"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261203_000048_retire_forum_outbox_reply_guard",
            vec!["m20261126_000047_allow_topic_solution_snapshot_replay"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260329_000005_create_forum_topic_tags",
            vec!["m20260329_000001_create_taxonomy_tables"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260712_000003_enforce_forum_relation_tenant_integrity",
            vec!["m20260711_000001_add_tenant_identity_key"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260716_000004_add_topic_field_cache_generation_trigger",
            vec!["m20260716_000000_create_field_definition_cache_generation"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260722_000005_seed_forum_relation_revisions",
            vec!["m20260722_000004_add_forum_mention_quote_relations"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260823_000029_add_forum_taxonomy_category_binding",
            vec!["m20260711_000001_add_tenant_identity_key"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260823_000030_backfill_forum_categories_to_taxonomy",
            vec![
                "m20260822_000011_create_taxonomy_category_presentations",
                "m20260823_000029_add_forum_taxonomy_category_binding",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260824_000031_retire_forum_category_legacy_storage",
            vec!["m20260823_000030_backfill_forum_categories_to_taxonomy"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260916_000032_clean_forum_category_canonical_taxonomy",
            vec!["m20260824_000031_retire_forum_category_legacy_storage"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261008_000037_create_forum_topic_routes",
            vec!["m20260924_000036_add_forum_attachment_relations"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261009_000038_allow_pending_forum_topic_status",
            vec!["m20260712_000004_enforce_forum_status_lifecycle"],
        ),
    ]
}

/// Canonical installed-module identity used by both the runtime and inventory.
pub const MODULE_SLUG: &str = "forum";

/// The Forum owner's schema contribution, without the runtime or UI.
pub struct ForumMigrationSource;

impl MigrationSource for ForumMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migration_dependencies()
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        vec![
            MigrationSafetyMetadata::new(
                "m20261225_000052_repair_forum_relation_revision_copy_aliases",
                MigrationSafetyClass::MaintenanceOnly,
                MigrationPhaseConstraint::MaintenanceWindow,
            ),
            MigrationSafetyMetadata::new(
                "m20261203_000048_retire_forum_outbox_reply_guard",
                MigrationSafetyClass::MaintenanceOnly,
                MigrationPhaseConstraint::MaintenanceWindow,
            ),
            MigrationSafetyMetadata::new(
                "m20261209_000049_version_forum_route_delete_visibility",
                MigrationSafetyClass::MaintenanceOnly,
                MigrationPhaseConstraint::MaintenanceWindow,
            ),
            MigrationSafetyMetadata::new(
                "m20261209_000050_allow_archived_subscription_clear",
                MigrationSafetyClass::MaintenanceOnly,
                MigrationPhaseConstraint::MaintenanceWindow,
            ),
        ]
    }
}

// On a fresh Iggy schema the Outbox filter is never installed. Its creation
// and later removal share one replacement that retains the Forum guards.
const FORUM_LEGACY_FILTER_STEPS: [&str; 2] = [
    "m20260713_000007_enforce_forum_reply_publication",
    "m20261203_000048_retire_forum_outbox_reply_guard",
];

pub struct FreshIggyForumMigrationSource;

impl rustok_core::MigrationSource for FreshIggyForumMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        let source = ForumMigrationSource;
        let mut migrations = rustok_core::MigrationSource::migrations(&source);
        migrations.retain(|step| !FORUM_LEGACY_FILTER_STEPS.contains(&step.name()));
        migrations.push(Box::new(FreshIggyReplyPublication));
        migrations
    }

    fn migration_dependencies(&self) -> Vec<rustok_core::MigrationDependencyDescriptor> {
        let source = ForumMigrationSource;
        let mut dependencies = rustok_core::MigrationSource::migration_dependencies(&source);
        dependencies.retain(|step| !FORUM_LEGACY_FILTER_STEPS.contains(&step.migration));
        dependencies
    }

    fn migration_safety_metadata(&self) -> Vec<rustok_core::MigrationSafetyMetadata> {
        let source = ForumMigrationSource;
        let mut metadata = rustok_core::MigrationSource::migration_safety_metadata(&source);
        metadata.retain(|step| !FORUM_LEGACY_FILTER_STEPS.contains(&step.migration));
        metadata
    }
}

struct FreshIggyReplyPublication;

impl sea_orm_migration::MigrationName for FreshIggyReplyPublication {
    fn name(&self) -> &str {
        "m20260713_000007_enforce_forum_reply_publication_iggy"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for FreshIggyReplyPublication {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &sea_orm_migration::SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Err(DbErr::Migration("fresh Iggy requires PostgreSQL".into()));
        }
        if manager.has_table("sys_events").await? {
            return Err(DbErr::Migration(
                "fresh Iggy requires a schema without sys_events".into(),
            ));
        }
        manager
            .get_connection()
            .execute_unprepared(include_str!("fresh_iggy_reply_publication.sql"))
            .await?;
        Ok(())
    }
}
