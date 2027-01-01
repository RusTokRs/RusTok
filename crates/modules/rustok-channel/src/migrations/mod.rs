mod shared;

mod m20260325_000001_create_channels;
mod m20260325_000002_create_channel_targets;
mod m20260325_000003_create_channel_module_bindings;
mod m20260325_000004_create_channel_oauth_apps;
mod m20260326_000005_add_channel_targets_type_value_index;
mod m20260327_000006_add_channels_is_default;
mod m20260327_000007_create_channel_resolution_policy_sets;
mod m20260327_000008_create_channel_resolution_policy_rules;
mod m20260716_000009_create_channel_resolution_invalidation_state;
mod m20260730_000010_add_channel_index_revision;
mod m20260731_000011_add_channel_index_tombstones;
mod m20260807_000012_add_channel_index_identity_generation;
mod m20261126_000013_channel_lifecycle_invariants;
mod m20261208_000014_localize_channel_names;
mod m20261209_000015_channel_translation_journal;
mod m20261213_000016_enforce_channel_default_and_target_scope;
mod m20261213_000017_enforce_channel_rule_tenant_scope;
mod m20261213_000018_unique_channel_target_identity;
mod m20261213_000019_guard_resolution_generation;
mod m20261213_000020_canonical_index_identity_slugs;
mod m20261213_000021_enforce_oauth_binding_tenant_scope;
mod m20261214_000022_bind_legacy_homepages_to_default_channel;
mod m20261214_000023_bind_legacy_shop_routes_to_default_channel;
mod m20261224_000024_retire_channel_module_bindings;
mod m20261224_000025_archive_channel_module_bindings;
mod m20270101_000026_materialize_channel_language_policy;

use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;

/// Legacy-policy fixtures deliberately stop before this production cutover.
pub const MODULE_BINDING_RETIREMENT_MIGRATION: &str =
    "m20261224_000024_retire_channel_module_bindings";
pub const MODULE_BINDING_ARCHIVE_MIGRATION: &str =
    "m20261224_000025_archive_channel_module_bindings";

/// The process must not admit frontend traffic before the cutover that
/// preserves meaningful legacy restrictions and freezes the old writers.
pub async fn require_module_binding_retirement(
    db: &sea_orm_migration::sea_orm::DatabaseConnection,
) -> Result<(), sea_orm_migration::sea_orm::DbErr> {
    m20261224_000025_archive_channel_module_bindings::require_archive(db).await
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260325_000001_create_channels::Migration),
        Box::new(m20260325_000002_create_channel_targets::Migration),
        Box::new(m20260325_000003_create_channel_module_bindings::Migration),
        Box::new(m20260325_000004_create_channel_oauth_apps::Migration),
        Box::new(m20260326_000005_add_channel_targets_type_value_index::Migration),
        Box::new(m20260327_000006_add_channels_is_default::Migration),
        Box::new(m20260327_000007_create_channel_resolution_policy_sets::Migration),
        Box::new(m20260327_000008_create_channel_resolution_policy_rules::Migration),
        Box::new(m20260716_000009_create_channel_resolution_invalidation_state::Migration),
        Box::new(m20260730_000010_add_channel_index_revision::Migration),
        Box::new(m20260731_000011_add_channel_index_tombstones::Migration),
        Box::new(m20260807_000012_add_channel_index_identity_generation::Migration),
        Box::new(m20261126_000013_channel_lifecycle_invariants::Migration),
        Box::new(m20261208_000014_localize_channel_names::Migration),
        Box::new(m20261209_000015_channel_translation_journal::Migration),
        Box::new(m20261213_000016_enforce_channel_default_and_target_scope::Migration),
        Box::new(m20261213_000017_enforce_channel_rule_tenant_scope::Migration),
        Box::new(m20261213_000018_unique_channel_target_identity::Migration),
        Box::new(m20261213_000019_guard_resolution_generation::Migration),
        Box::new(m20261213_000020_canonical_index_identity_slugs::Migration),
        Box::new(m20261213_000021_enforce_oauth_binding_tenant_scope::Migration),
        Box::new(m20261214_000022_bind_legacy_homepages_to_default_channel::Migration),
        Box::new(m20261214_000023_bind_legacy_shop_routes_to_default_channel::Migration),
        Box::new(m20261224_000024_retire_channel_module_bindings::Migration),
        Box::new(m20261224_000025_archive_channel_module_bindings::Migration),
        Box::new(m20270101_000026_materialize_channel_language_policy::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20260325_000004_create_channel_oauth_apps",
            vec!["m20260308_000001_create_oauth_apps"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261213_000021_enforce_oauth_binding_tenant_scope",
            vec!["m20260720_000002_enforce_oauth_tenant_integrity"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261214_000022_bind_legacy_homepages_to_default_channel",
            vec![
                "m20250101_000060_create_tenant_modules",
                "m20261213_000016_enforce_channel_default_and_target_scope",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261214_000023_bind_legacy_shop_routes_to_default_channel",
            vec!["m20261214_000022_bind_legacy_homepages_to_default_channel"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261224_000024_retire_channel_module_bindings",
            vec!["m20261214_000023_bind_legacy_shop_routes_to_default_channel"],
        ),
        MigrationDependencyDescriptor::new(
            MODULE_BINDING_ARCHIVE_MIGRATION,
            vec![MODULE_BINDING_RETIREMENT_MIGRATION],
        ),
        MigrationDependencyDescriptor::new(
            "m20270101_000026_materialize_channel_language_policy",
            vec![
                MODULE_BINDING_ARCHIVE_MIGRATION,
                "m20260726_000001_enforce_tenant_locale_policy",
            ],
        ),
    ]
}
