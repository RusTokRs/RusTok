mod shared;

mod m20250130_000012_create_commerce_products;
mod m20250130_000013_create_commerce_options;
mod m20250130_000014_create_commerce_variants;
mod m20260301_000001_alter_product_variants_add_fields;
mod m20260316_000002_create_product_field_definitions;
mod m20260325_000003_align_runtime_compatibility_columns;
mod m20260329_000001_create_product_tags;
mod m20260405_000004_add_variant_shipping_profile_slug;
mod m20260405_000005_add_product_shipping_profile_slug;
mod m20260405_000006_add_is_localized_to_product_field_definitions;
mod m20260405_000007_expand_product_locale_storage_columns;
mod m20260409_000007_add_product_seller_id;
mod m20260701_000001_create_product_catalog_attributes;
mod m20260701_000002_add_product_catalog_tenant_consistency_constraints;
mod m20260711_000001_product_status_enum;
mod m20260711_000002_enforce_product_tenant_integrity;
mod m20260711_000003_enforce_catalog_value_invariants;
mod m20260711_000004_normalize_product_channel_visibility;
mod m20260716_000002_add_product_field_cache_generation_trigger;
mod m20260725_000001_remove_product_image_media_foreign_key;
mod m20260725_000002_enforce_catalog_category_tree_invariants;
mod m20260725_000003_remove_transitional_catalog_columns;
mod m20260730_000001_add_product_index_revision;
mod m20260730_000002_add_product_variant_index_revision;
mod m20260731_000003_bump_product_index_revision_for_variant_membership;
mod m20260731_000004_add_product_index_tombstones;
mod m20260806_000005_add_product_index_locale_refresh_ledger;
mod m20260806_000006_add_product_variant_index_refresh_ledger;
mod m20260806_000007_add_product_index_refresh_relay_cursors;
mod m20260807_000008_add_product_sales_channel_index_relation_snapshots;
// Immutable migration history is retained; the next migration removes the
// versioned database objects so the live schema exposes only canonical names.
mod m20260807_000009_add_product_index_graph_v3_projection_snapshots;
mod m20260807_000010_canonicalize_product_index_graph_projection;
mod m20260807_000011_add_product_sales_channel_relation_freshness;
mod m20260807_000012_add_product_sales_channel_relation_convergence;
mod m20260812_000013_normalize_catalog_category_translation_locales;
mod m20260813_000014_canonicalize_product_metadata_tags;
mod m20260828_000015_add_product_taxonomy_category_binding;
mod m20260829_000016_backfill_product_categories_to_taxonomy;
mod m20260829_000017_add_product_category_seo_translations;
mod m20260829_000018_retire_product_category_legacy_translations;
mod m20260829_000019_retire_product_category_closure_invariant;
mod m20260829_000020_retire_product_category_closure_storage;
mod m20260906_000021_retire_product_image_alt_storage;
mod m20260907_000022_add_product_translation_change_journal;
mod m20260908_000023_add_product_variant_translation_change_journal;
mod m20260908_000024_add_product_option_translation_change_journal;
mod m20260909_000025_add_product_image_translation_change_journal;
mod m20260913_000026_add_product_attribute_translation_change_journal;
mod m20260913_000027_add_product_attribute_schema_translation_change_journal;
mod m20260913_000028_add_product_category_form_translation_change_journal;
mod m20260913_000029_add_product_attribute_value_translation_target;
mod m20260913_000030_add_product_variant_attribute_value_translation_target;
mod m20260913_000031_add_product_category_seo_translation_target;
mod m20260916_000032_clean_product_category_canonical_taxonomy;
mod m20260918_000033_create_variant_axes_and_invariants;
mod m20260927_000034_normalize_product_translation_locales;
mod m20261007_000035_add_product_revision;
mod m20261017_000036_add_sqlite_tenant_identity_keys;
mod m20261018_000037_create_product_media_releases;
mod m20261026_000038_create_variant_axes_tables;
pub mod m20261104_000039_create_product_brands;
mod m20261109_000040_fix_index_graph_update_trigger;
pub mod m20261116_000041_move_product_attached_localized_values;
pub mod m20261116_000042_add_product_flex_schema_projection;
mod m20261116_000043_order_product_index_refresh_ledger_commits;
mod m20261117_000044_order_product_channel_convergence_commits;
mod m20261125_000045_fix_variant_attribute_translation_delete_revision;
mod m20261125_000046_fix_product_attribute_value_translation_delete_revision;
mod m20261126_000047_add_product_variant_revision;
mod m20261126_000048_bump_product_revision_for_variant_membership;
mod m20261126_000049_fix_variant_combination_identity_revision_updates;
mod m20261202_000050_enforce_product_channel_visibility;
mod m20261203_000051_create_product_index_refresh_causes;
mod m20261208_000052_order_product_translation_change_commits;
mod m20261208_000053_order_product_child_translation_change_commits;
mod m20261208_000054_order_product_schema_translation_change_commits;
mod m20261214_000055_add_variant_image_attachment;
mod m20261228_000056_create_product_publication_days;

use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20250130_000012_create_commerce_products::Migration),
        Box::new(m20250130_000013_create_commerce_options::Migration),
        Box::new(m20250130_000014_create_commerce_variants::Migration),
        Box::new(m20260301_000001_alter_product_variants_add_fields::Migration),
        Box::new(m20260316_000002_create_product_field_definitions::Migration),
        Box::new(m20260325_000003_align_runtime_compatibility_columns::Migration),
        Box::new(m20260329_000001_create_product_tags::Migration),
        Box::new(m20260405_000004_add_variant_shipping_profile_slug::Migration),
        Box::new(m20260405_000005_add_product_shipping_profile_slug::Migration),
        Box::new(m20260405_000006_add_is_localized_to_product_field_definitions::Migration),
        Box::new(m20260405_000007_expand_product_locale_storage_columns::Migration),
        Box::new(m20260409_000007_add_product_seller_id::Migration),
        Box::new(m20260701_000001_create_product_catalog_attributes::Migration),
        Box::new(m20260701_000002_add_product_catalog_tenant_consistency_constraints::Migration),
        Box::new(m20260711_000001_product_status_enum::Migration),
        Box::new(m20260711_000002_enforce_product_tenant_integrity::Migration),
        Box::new(m20260711_000003_enforce_catalog_value_invariants::Migration),
        Box::new(m20260711_000004_normalize_product_channel_visibility::Migration),
        Box::new(m20260716_000002_add_product_field_cache_generation_trigger::Migration),
        Box::new(m20260725_000001_remove_product_image_media_foreign_key::Migration),
        Box::new(m20260725_000002_enforce_catalog_category_tree_invariants::Migration),
        Box::new(m20260725_000003_remove_transitional_catalog_columns::Migration),
        Box::new(m20260730_000001_add_product_index_revision::Migration),
        Box::new(m20260730_000002_add_product_variant_index_revision::Migration),
        Box::new(m20260731_000003_bump_product_index_revision_for_variant_membership::Migration),
        Box::new(m20260731_000004_add_product_index_tombstones::Migration),
        Box::new(m20260806_000005_add_product_index_locale_refresh_ledger::Migration),
        Box::new(m20260806_000006_add_product_variant_index_refresh_ledger::Migration),
        Box::new(m20260806_000007_add_product_index_refresh_relay_cursors::Migration),
        Box::new(m20260807_000008_add_product_sales_channel_index_relation_snapshots::Migration),
        Box::new(m20260807_000009_add_product_index_graph_v3_projection_snapshots::Migration),
        Box::new(m20260807_000010_canonicalize_product_index_graph_projection::Migration),
        Box::new(m20260807_000011_add_product_sales_channel_relation_freshness::Migration),
        Box::new(m20260807_000012_add_product_sales_channel_relation_convergence::Migration),
        Box::new(m20260812_000013_normalize_catalog_category_translation_locales::Migration),
        Box::new(m20260813_000014_canonicalize_product_metadata_tags::Migration),
        Box::new(m20260828_000015_add_product_taxonomy_category_binding::Migration),
        Box::new(m20260829_000016_backfill_product_categories_to_taxonomy::Migration),
        Box::new(m20260829_000017_add_product_category_seo_translations::Migration),
        Box::new(m20260829_000018_retire_product_category_legacy_translations::Migration),
        Box::new(m20260829_000019_retire_product_category_closure_invariant::Migration),
        Box::new(m20260829_000020_retire_product_category_closure_storage::Migration),
        Box::new(m20260906_000021_retire_product_image_alt_storage::Migration),
        Box::new(m20260907_000022_add_product_translation_change_journal::Migration),
        Box::new(m20260908_000023_add_product_variant_translation_change_journal::Migration),
        Box::new(m20260908_000024_add_product_option_translation_change_journal::Migration),
        Box::new(m20260909_000025_add_product_image_translation_change_journal::Migration),
        Box::new(m20260913_000026_add_product_attribute_translation_change_journal::Migration),
        Box::new(
            m20260913_000027_add_product_attribute_schema_translation_change_journal::Migration,
        ),
        Box::new(m20260913_000028_add_product_category_form_translation_change_journal::Migration),
        Box::new(m20260913_000029_add_product_attribute_value_translation_target::Migration),
        Box::new(
            m20260913_000030_add_product_variant_attribute_value_translation_target::Migration,
        ),
        Box::new(m20260913_000031_add_product_category_seo_translation_target::Migration),
        Box::new(m20260916_000032_clean_product_category_canonical_taxonomy::Migration),
        Box::new(m20260918_000033_create_variant_axes_and_invariants::Migration),
        Box::new(m20260927_000034_normalize_product_translation_locales::Migration),
        Box::new(m20261007_000035_add_product_revision::Migration),
        Box::new(m20261017_000036_add_sqlite_tenant_identity_keys::Migration),
        Box::new(m20261018_000037_create_product_media_releases::Migration),
        Box::new(m20261026_000038_create_variant_axes_tables::Migration),
        Box::new(m20261104_000039_create_product_brands::Migration),
        Box::new(m20261109_000040_fix_index_graph_update_trigger::Migration),
        Box::new(m20261116_000041_move_product_attached_localized_values::Migration),
        Box::new(m20261116_000042_add_product_flex_schema_projection::Migration),
        Box::new(m20261116_000043_order_product_index_refresh_ledger_commits::Migration),
        Box::new(m20261117_000044_order_product_channel_convergence_commits::Migration),
        Box::new(m20261125_000045_fix_variant_attribute_translation_delete_revision::Migration),
        Box::new(
            m20261125_000046_fix_product_attribute_value_translation_delete_revision::Migration,
        ),
        Box::new(m20261126_000047_add_product_variant_revision::Migration),
        Box::new(m20261126_000048_bump_product_revision_for_variant_membership::Migration),
        Box::new(m20261126_000049_fix_variant_combination_identity_revision_updates::Migration),
        Box::new(m20261202_000050_enforce_product_channel_visibility::Migration),
        Box::new(m20261203_000051_create_product_index_refresh_causes::Migration),
        Box::new(m20261208_000052_order_product_translation_change_commits::Migration),
        Box::new(m20261208_000053_order_product_child_translation_change_commits::Migration),
        Box::new(m20261208_000054_order_product_schema_translation_change_commits::Migration),
        Box::new(m20261214_000055_add_variant_image_attachment::Migration),
        Box::new(m20261228_000056_create_product_publication_days::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20261228_000056_create_product_publication_days",
            vec![
                "m20261214_000055_add_variant_image_attachment",
                "m20261202_000050_enforce_product_channel_visibility",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261214_000055_add_variant_image_attachment",
            vec!["m20261208_000054_order_product_schema_translation_change_commits"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261208_000054_order_product_schema_translation_change_commits",
            vec![
                "m20261208_000053_order_product_child_translation_change_commits",
                "m20260913_000026_add_product_attribute_translation_change_journal",
                "m20260913_000027_add_product_attribute_schema_translation_change_journal",
                "m20260913_000028_add_product_category_form_translation_change_journal",
                "m20260913_000029_add_product_attribute_value_translation_target",
                "m20260913_000030_add_product_variant_attribute_value_translation_target",
                "m20260913_000031_add_product_category_seo_translation_target",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261208_000053_order_product_child_translation_change_commits",
            vec![
                "m20261208_000052_order_product_translation_change_commits",
                "m20260908_000023_add_product_variant_translation_change_journal",
                "m20260909_000025_add_product_image_translation_change_journal",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261208_000052_order_product_translation_change_commits",
            vec!["m20260907_000022_add_product_translation_change_journal"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261203_000051_create_product_index_refresh_causes",
            vec!["m20261116_000043_order_product_index_refresh_ledger_commits"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261202_000050_enforce_product_channel_visibility",
            vec!["m20260711_000004_normalize_product_channel_visibility"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261117_000044_order_product_channel_convergence_commits",
            vec!["m20260807_000012_add_product_sales_channel_relation_convergence"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261125_000045_fix_variant_attribute_translation_delete_revision",
            vec!["m20260913_000030_add_product_variant_attribute_value_translation_target"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261125_000046_fix_product_attribute_value_translation_delete_revision",
            vec!["m20260913_000029_add_product_attribute_value_translation_target"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261126_000047_add_product_variant_revision",
            vec![
                "m20260730_000002_add_product_variant_index_revision",
                "m20260731_000004_add_product_index_tombstones",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261126_000048_bump_product_revision_for_variant_membership",
            vec![
                "m20260730_000001_add_product_index_revision",
                "m20260731_000003_bump_product_index_revision_for_variant_membership",
                "m20261007_000035_add_product_revision",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261126_000049_fix_variant_combination_identity_revision_updates",
            vec![
                "m20260918_000033_create_variant_axes_and_invariants",
                "m20261126_000047_add_product_variant_revision",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261116_000043_order_product_index_refresh_ledger_commits",
            vec!["m20260806_000007_add_product_index_refresh_relay_cursors"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260329_000001_create_product_tags",
            vec!["m20260329_000001_create_taxonomy_tables"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260711_000002_enforce_product_tenant_integrity",
            vec![
                "m20260329_000001_create_product_tags",
                "m20260711_000001_add_tenant_identity_key",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260716_000002_add_product_field_cache_generation_trigger",
            vec!["m20260716_000000_create_field_definition_cache_generation"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260813_000014_canonicalize_product_metadata_tags",
            vec!["m20260812_000008_add_route_key_registry"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260828_000015_add_product_taxonomy_category_binding",
            vec![
                "m20260701_000002_add_product_catalog_tenant_consistency_constraints",
                "m20260711_000001_add_tenant_identity_key",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260829_000016_backfill_product_categories_to_taxonomy",
            vec![
                "m20260822_000010_create_taxonomy_category_hierarchy",
                "m20260828_000015_add_product_taxonomy_category_binding",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260916_000032_clean_product_category_canonical_taxonomy",
            vec!["m20260822_000010_create_taxonomy_category_hierarchy"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260918_000033_create_variant_axes_and_invariants",
            vec![
                "m20260701_000002_add_product_catalog_tenant_consistency_constraints",
                "m20260711_000002_enforce_product_tenant_integrity",
                "m20260711_000003_enforce_catalog_value_invariants",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261017_000036_add_sqlite_tenant_identity_keys",
            vec!["m20260701_000002_add_product_catalog_tenant_consistency_constraints"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261116_000041_move_product_attached_localized_values",
            vec![
                "m20260410_000001_cleanup_flex_attached_legacy_inline_metadata",
                "m20261017_000036_add_sqlite_tenant_identity_keys",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261116_000042_add_product_flex_schema_projection",
            vec!["m20260405_000006_add_is_localized_to_product_field_definitions"],
        ),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "product";

/// Historical schema contribution without loading the server feature.
pub struct ProductMigrationSource;

impl rustok_core::MigrationSource for ProductMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        self::migration_dependencies()
    }

    fn migration_safety_metadata(&self) -> Vec<rustok_core::MigrationSafetyMetadata> {
        [
            "m20261228_000056_create_product_publication_days",
            "m20261109_000040_fix_index_graph_update_trigger",
            "m20261116_000041_move_product_attached_localized_values",
            "m20261202_000050_enforce_product_channel_visibility",
        ]
        .into_iter()
        .map(|migration| {
            rustok_core::MigrationSafetyMetadata::new(
                migration,
                rustok_core::MigrationSafetyClass::MaintenanceOnly,
                rustok_core::MigrationPhaseConstraint::MaintenanceWindow,
            )
        })
        .collect()
    }
}
