mod m20260324_000001_create_search_settings;
mod m20260324_000002_create_search_documents;
mod m20260325_000003_create_search_query_logs;
mod m20260325_000004_create_search_query_clicks;
mod m20260325_000005_create_search_dictionaries;
mod m20260325_000006_add_search_typo_tolerance_indexes;
mod m20260721_000008_expand_search_query_locale_storage;
mod m20260730_000009_create_search_projection_inbox;
mod m20260731_000010_add_forum_projection_ingest_sequence;
mod m20260731_000011_add_forum_projection_ingest_sequence_lookup;
mod m20260731_000012_create_forum_owner_revision_checkpoints;
mod m20260921_000013_harden_search_settings_uniqueness;
mod m20261126_000014_expand_search_document_locale_storage;
mod m20261216_000015_create_search_product_channel_documents;
mod m20261216_000016_enroll_search_product_channel_scopes;
mod m20261216_000017_create_search_product_enrollment_fences;

use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260324_000001_create_search_settings::Migration),
        Box::new(m20260324_000002_create_search_documents::Migration),
        Box::new(m20260325_000003_create_search_query_logs::Migration),
        Box::new(m20260325_000004_create_search_query_clicks::Migration),
        Box::new(m20260325_000005_create_search_dictionaries::Migration),
        Box::new(m20260325_000006_add_search_typo_tolerance_indexes::Migration),
        Box::new(m20260721_000008_expand_search_query_locale_storage::Migration),
        Box::new(m20260730_000009_create_search_projection_inbox::Migration),
        Box::new(m20260731_000010_add_forum_projection_ingest_sequence::Migration),
        Box::new(m20260731_000011_add_forum_projection_ingest_sequence_lookup::Migration),
        Box::new(m20260731_000012_create_forum_owner_revision_checkpoints::Migration),
        Box::new(m20260921_000013_harden_search_settings_uniqueness::Migration),
        Box::new(m20261126_000014_expand_search_document_locale_storage::Migration),
        Box::new(m20261216_000015_create_search_product_channel_documents::Migration),
        Box::new(m20261216_000016_enroll_search_product_channel_scopes::Migration),
        Box::new(m20261216_000017_create_search_product_enrollment_fences::Migration),
    ]
}
