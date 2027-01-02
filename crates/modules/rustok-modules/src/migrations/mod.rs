mod m20250101_000060_create_tenant_modules;
mod m20260403_000061_create_registry_publish_tables;
mod m20260403_000062_create_registry_module_owners;
mod m20260403_000063_create_registry_governance_events;
mod m20260403_000064_add_registry_publish_request_publisher_identity;
mod m20260404_000065_create_registry_validation_jobs;
mod m20260404_000066_create_registry_validation_stages;
mod m20260408_000067_expand_registry_publish_request_governance_states;
mod m20260408_000068_expand_registry_validation_stage_runner_leases;
mod m20260412_000069_reset_registry_identity_and_artifacts;
mod m20260412_000070_split_registry_localized_metadata;
mod m20260419_000071_normalize_registry_governance_event_payloads;
mod m20260501_000076_create_module_operations;
mod m20260711_000001_module_artifact_installations;
mod m20260713_000002_module_artifact_admissions;
mod m20260713_000003_artifact_installation_rollback_pointer;
mod m20260713_000004_artifact_capability_grant_revision;
mod m20260713_000005_module_artifact_rollback_operations;
mod m20260715_000006_module_artifact_uninstall_operations;
mod m20260716_000007_artifact_migration_checkpoints;
mod m20260716_000008_module_artifact_deactivation_operations;
mod m20260716_000009_artifact_tenant_lifecycle;
mod m20260716_000010_artifact_data_broker;
mod m20260716_000011_artifact_data_namespace_lifecycle;
pub(crate) mod m20260716_000012_module_build_requests;
mod m20260716_000013_artifact_admission_commands;
mod m20260716_000014_artifact_secret_bindings;
mod m20260716_000015_artifact_execution_audit;
mod m20260716_000016_artifact_execution_audit_metrics;
mod m20260717_000017_create_registry_publish_build_staging;
mod m20260717_000018_artifact_event_deliveries;
mod m20260717_000019_artifact_schedule_deliveries;
mod m20260717_000020_artifact_schedule_cursors;
mod m20260717_000021_artifact_sandbox_policies;
mod m20260717_000023_artifact_binding_operations;
mod m20260717_000072_create_registry_publication_evidence;
mod m20260717_000073_add_registry_artifact_origin_and_external_staging;
mod m20260718_000025_artifact_data_objects;
mod m20260718_000026_artifact_data_object_operations;
mod m20260718_000027_artifact_data_object_gc_candidates;
mod m20260718_000028_artifact_data_object_upload_sessions;
mod m20260718_000029_artifact_data_indexes;
mod m20260718_000030_artifact_data_index_contracts;
mod m20260718_000031_artifact_data_exports;
mod m20260718_000074_add_registry_publication_idempotency;
mod m20260720_000032_artifact_binding_operation_rls;
mod m20260722_000033_artifact_data_snapshots;
mod m20260722_000034_static_promotions;
pub(crate) mod m20260722_000035_static_distribution_rollouts;
mod m20260722_000036_artifact_security_state;
mod m20260722_000037_policy_revision_cursors;
mod m20260726_000038_artifact_data_object_deletions;
mod m20260726_000039_artifact_data_record_deletions;
mod m20260727_000040_registry_platform_admission_contracts;
mod m20260727_000041_registry_release_artifact_contracts;
mod m20260808_000075_create_module_operation_override_states;
pub(crate) mod m20260814_000042_artifact_node_reconciliation;
mod m20260822_000043_artifact_ui_contribution_locks;
pub(crate) mod m20260822_000044_module_build_execution_claims;
pub(crate) mod m20260901_000045_artifact_admission_reverification_operations;
pub(crate) mod m20260902_000046_module_transition_and_retention_tables;
pub(crate) mod m20260903_000047_artifact_data_copy_operations;
pub(crate) mod m20260903_000048_artifact_data_object_copy_operations;
pub(crate) mod m20260903_000049_artifact_data_snapshot_and_recovery_operations;
pub(crate) mod m20260904_000051_static_localized_settings;
pub(crate) mod m20260904_000052_static_settings_change_cursor;
pub(crate) mod m20260904_000053_static_settings_source_locale;
mod m20261021_000054_static_lifecycle_claim_lease;
mod m20261021_000055_module_security_epoch;
mod m20261021_000056_drop_production_operations;
pub(crate) mod m20261022_000057_admitted_oci_releases;
pub(crate) mod m20261022_000058_module_source_objects;
pub(crate) mod m20261022_000059_module_operations_tool;
mod m20261027_000077_executor_readiness_validity;
mod m20261027_000078_registry_release_unyank_operations;
mod m20261027_000079_module_operation_idempotency_indexes;
mod m20261027_000080_policy_revision_cursor_sequences;
mod m20261027_000081_transition_intervention_required_state;
mod m20261027_000082_gc_candidate_claims;
mod m20261027_000083_artifact_permission_registration_status;
mod m20261027_000084_module_operation_result_snapshot;
mod m20261027_000085_artifact_ui_resources;
mod m20261027_000086_gc_candidate_platform_discovery_policy;
mod m20261027_000087_executor_pools;
mod m20261029_000088_scoped_admission;
mod m20261030_000089_lifecycle_hook_settings;
mod m20261102_000090_journal_uuid_uniqueness;
mod m20261103_000091_tenant_identity_indexes;
mod m20261117_000092_delivery_claim_tokens;
pub(crate) mod m20261117_000093_settings_claim_fences;
pub(crate) mod m20261127_000094_artifact_deployment_readiness;
mod m20261127_000095_artifact_selection_generation;
pub(crate) mod m20261127_000096_registry_release_authority;
pub(crate) mod m20261127_000097_operational_maintenance_authority;
mod m20261127_000098_registry_platform_lock_order;
mod m20261127_000099_registry_release_fk_fences;
mod m20261127_000100_registry_request_fk_fences;
mod m20261127_000101_registry_authority_witness_integrity;
mod m20261127_000102_security_epoch_integrity;
mod m20261127_000103_artifact_http_effect_receipts;
mod m20261127_000104_lifecycle_cursor_integrity;
mod m20261127_000105_static_intent_authority_generation;
mod m20261128_000106_security_receipt_key_fence;
mod m20261128_000107_activation_fence_integrity;
mod m20261201_000218_require_registry_witness_effect;
mod m20261201_000220_fence_all_activation_scopes;
mod m20261201_000224_require_sealed_permission_registration;
mod m20261202_000225_require_registry_release_owner_fence;
mod m20261208_000226_bind_transition_rollback_receipts;
mod m20261208_000227_fence_blob_gc_retention_admission;
mod m20261208_000228_preserve_blob_gc_revision_authority;
mod m20261208_000229_reserve_private_object_keys;
mod m20261208_000230_snapshot_physical_key_authority;
mod m20261208_000231_guard_snapshot_copy_intent_identity;
mod m20261208_000232_object_migration_physical_keys;
mod m20261208_000233_blob_generation_authority;
pub(crate) mod m20261208_000234_bind_node_claim_payload_generation;
mod m20261208_000235_bind_blob_gc_generation;
mod m20261208_000236_prepare_legacy_blob_copies;
mod m20261208_000237_artifact_storage_cutover_drain;
mod m20261208_000238_legacy_cas_effect_journal;
mod m20261208_000239_legacy_cas_worker_identity;
mod m20261208_000240_legacy_cas_reconciliation;
mod m20261208_000241_legacy_cas_worker_shutdown;
mod m20261208_000242_legacy_cas_credential_fence;
pub(crate) mod m20261208_000300_native_candidate_build_inputs;
mod m20261208_000301_storage_principal_registry;
mod m20261208_000302_storage_credential_issuance;
mod m20261208_000303_storage_credential_dispatch;
pub(crate) mod m20261209_000001_native_candidate_build_leases;
pub(crate) mod m20261210_000001_native_candidate_lease_renewals;
mod m20261212_000304_snapshot_scan_cursors;
mod m20261212_000305_restore_cancel_before_copy;
mod m20261212_000306_snapshot_collection_create_identity;
mod m20261212_000307_snapshot_put_effects;
mod m20261212_000308_snapshot_put_reconciliation;
mod m20261212_000309_restore_cancellation_drain;
mod m20261212_000310_abandoned_restore_keys;
mod m20261212_000311_restore_cleanup_authorizations;
mod m20261212_000312_restore_cleanup_absence;
mod m20261212_000313_restore_cleanup_finalization;
mod m20261212_000314_restore_delete_effects;
mod m20261212_000315_restore_delete_reconciliation;
mod m20261212_000316_restore_version_attempts;
mod m20261212_000317_restore_version_history;
mod m20261212_000318_restore_version_issuances;
mod m20261212_000319_storage_principal_purposes;
mod m20261212_000320_storage_principal_history;
mod m20261212_000321_storage_principal_registration_mirror;
mod m20261212_000322_storage_principal_changes;
mod m20261212_000323_storage_principal_change_fence;
pub(crate) mod m20261213_000324_native_predecessor_drains;
mod m20261214_000325_native_drain_authorizations;
mod m20261214_000326_native_launch_authorizations;
mod m20261214_000327_native_launch_boot;
mod m20261214_000328_native_worker_admissions;
mod m20261214_000329_native_traffic_authorizations;
mod m20261214_000330_native_ingress_authorizations;
mod m20261214_000331_native_ingress_observations;
mod m20261214_000332_native_serving_leases;
mod m20261214_000333_native_drain_decision_expiry;
mod m20261214_000334_native_serving_activations;
mod m20261214_000335_native_activation_continuity;
mod m20261219_000336_rollout_hold_operation_index;
mod m20261219_000337_fence_data_object_gc_retention;
mod m20261223_000338_publication_receipt_revision;
mod m20261223_000339_artifact_security_state_integrity;
mod m20261223_000340_artifact_queue_drain_receipts;
mod m20261223_000341_delivery_lease_retry_authority;
mod m20261223_000342_schedule_running_binding_index;
pub(crate) mod m20261223_000343_native_intake_rowid_guard;
mod m20261224_000344_registry_review_revisions;
mod m20261224_000345_registry_attachment_receipt_witness;
mod m20261224_000346_author_signature_attachment_witness;
mod m20261224_000347_registry_staged_evidence_witness;
mod m20261224_000348_registry_stage_approval_witness;
mod m20261224_000349_registry_validation_job_claims;
mod m20261224_000350_registry_decision_receipts;
mod m20261224_000351_registry_command_receipts;
pub(crate) mod m20261224_000352_module_build_execution_fence;
pub(crate) mod m20261225_000353_module_build_settlement;
mod m20261225_000354_native_module_grants;
mod m20261226_000355_registry_request_id_width;
mod m20261226_000356_native_server_publications;
mod m20261227_000357_native_release_admissions;
mod m20261227_000358_native_owner_assignments;
mod m20261227_000359_native_server_publication_intents;
mod m20261227_000360_native_release_bundle_intents;
mod m20261227_000361_native_release_install_grants;
mod m20261227_000362_registry_external_oci_identity;
mod m20261228_000363_artifact_private_write_reservations_index;
pub(crate) mod m20261228_000364_direct_write_reconciliation;
pub(crate) mod m20270102_000365_static_settings_schema_archive;
pub(crate) mod m20270102_000366_static_settings_schema_identity;

use sea_orm_migration::prelude::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20250101_000060_create_tenant_modules::Migration),
        Box::new(m20260403_000061_create_registry_publish_tables::Migration),
        Box::new(m20260403_000062_create_registry_module_owners::Migration),
        Box::new(m20260403_000063_create_registry_governance_events::Migration),
        Box::new(m20260403_000064_add_registry_publish_request_publisher_identity::Migration),
        Box::new(m20260404_000065_create_registry_validation_jobs::Migration),
        Box::new(m20260404_000066_create_registry_validation_stages::Migration),
        Box::new(m20260408_000067_expand_registry_publish_request_governance_states::Migration),
        Box::new(m20260408_000068_expand_registry_validation_stage_runner_leases::Migration),
        Box::new(m20260412_000069_reset_registry_identity_and_artifacts::Migration),
        Box::new(m20260412_000070_split_registry_localized_metadata::Migration),
        Box::new(m20260419_000071_normalize_registry_governance_event_payloads::Migration),
        Box::new(m20260501_000076_create_module_operations::Migration),
        Box::new(m20260711_000001_module_artifact_installations::Migration),
        Box::new(m20260713_000002_module_artifact_admissions::Migration),
        Box::new(m20260713_000003_artifact_installation_rollback_pointer::Migration),
        Box::new(m20260713_000004_artifact_capability_grant_revision::Migration),
        Box::new(m20260713_000005_module_artifact_rollback_operations::Migration),
        Box::new(m20260715_000006_module_artifact_uninstall_operations::Migration),
        Box::new(m20260716_000007_artifact_migration_checkpoints::Migration),
        Box::new(m20260716_000008_module_artifact_deactivation_operations::Migration),
        Box::new(m20260716_000009_artifact_tenant_lifecycle::Migration),
        Box::new(m20260716_000010_artifact_data_broker::Migration),
        Box::new(m20260716_000011_artifact_data_namespace_lifecycle::Migration),
        Box::new(m20260716_000012_module_build_requests::Migration),
        Box::new(m20260716_000013_artifact_admission_commands::Migration),
        Box::new(m20260716_000014_artifact_secret_bindings::Migration),
        Box::new(m20260716_000015_artifact_execution_audit::Migration),
        Box::new(m20260716_000016_artifact_execution_audit_metrics::Migration),
        Box::new(m20260717_000017_create_registry_publish_build_staging::Migration),
        Box::new(m20260717_000018_artifact_event_deliveries::Migration),
        Box::new(m20260717_000019_artifact_schedule_deliveries::Migration),
        Box::new(m20260717_000020_artifact_schedule_cursors::Migration),
        Box::new(m20260717_000021_artifact_sandbox_policies::Migration),
        Box::new(m20260717_000023_artifact_binding_operations::Migration),
        Box::new(m20260717_000072_create_registry_publication_evidence::Migration),
        Box::new(m20260717_000073_add_registry_artifact_origin_and_external_staging::Migration),
        Box::new(m20260718_000025_artifact_data_objects::Migration),
        Box::new(m20260718_000026_artifact_data_object_operations::Migration),
        Box::new(m20260718_000027_artifact_data_object_gc_candidates::Migration),
        Box::new(m20260718_000028_artifact_data_object_upload_sessions::Migration),
        Box::new(m20260718_000029_artifact_data_indexes::Migration),
        Box::new(m20260718_000030_artifact_data_index_contracts::Migration),
        Box::new(m20260718_000031_artifact_data_exports::Migration),
        Box::new(m20260718_000074_add_registry_publication_idempotency::Migration),
        Box::new(m20260720_000032_artifact_binding_operation_rls::Migration),
        Box::new(m20260722_000033_artifact_data_snapshots::Migration),
        Box::new(m20260722_000034_static_promotions::Migration),
        Box::new(m20260722_000035_static_distribution_rollouts::Migration),
        Box::new(m20260722_000036_artifact_security_state::Migration),
        Box::new(m20260722_000037_policy_revision_cursors::Migration),
        Box::new(m20260726_000038_artifact_data_object_deletions::Migration),
        Box::new(m20260726_000039_artifact_data_record_deletions::Migration),
        Box::new(m20260727_000040_registry_platform_admission_contracts::Migration),
        Box::new(m20260727_000041_registry_release_artifact_contracts::Migration),
        Box::new(m20260808_000075_create_module_operation_override_states::Migration),
        Box::new(m20260814_000042_artifact_node_reconciliation::Migration),
        Box::new(m20260822_000043_artifact_ui_contribution_locks::Migration),
        Box::new(m20260822_000044_module_build_execution_claims::Migration),
        Box::new(m20260901_000045_artifact_admission_reverification_operations::Migration),
        Box::new(m20260902_000046_module_transition_and_retention_tables::Migration),
        Box::new(m20260903_000047_artifact_data_copy_operations::Migration),
        Box::new(m20260903_000048_artifact_data_object_copy_operations::Migration),
        Box::new(m20260903_000049_artifact_data_snapshot_and_recovery_operations::Migration),
        Box::new(m20260904_000051_static_localized_settings::Migration),
        Box::new(m20260904_000052_static_settings_change_cursor::Migration),
        Box::new(m20260904_000053_static_settings_source_locale::Migration),
        Box::new(m20261021_000054_static_lifecycle_claim_lease::Migration),
        Box::new(m20261021_000055_module_security_epoch::Migration),
        Box::new(m20261021_000056_drop_production_operations::Migration),
        Box::new(m20261022_000057_admitted_oci_releases::Migration),
        Box::new(m20261022_000058_module_source_objects::Migration),
        Box::new(m20261022_000059_module_operations_tool::Migration),
        Box::new(m20261027_000077_executor_readiness_validity::Migration),
        Box::new(m20261027_000078_registry_release_unyank_operations::Migration),
        Box::new(m20261027_000079_module_operation_idempotency_indexes::Migration),
        Box::new(m20261027_000080_policy_revision_cursor_sequences::Migration),
        Box::new(m20261027_000081_transition_intervention_required_state::Migration),
        Box::new(m20261027_000082_gc_candidate_claims::Migration),
        Box::new(m20261027_000083_artifact_permission_registration_status::Migration),
        Box::new(m20261027_000084_module_operation_result_snapshot::Migration),
        Box::new(m20261027_000085_artifact_ui_resources::Migration),
        Box::new(m20261027_000086_gc_candidate_platform_discovery_policy::Migration),
        Box::new(m20261027_000087_executor_pools::Migration),
        Box::new(m20261029_000088_scoped_admission::Migration),
        Box::new(m20261030_000089_lifecycle_hook_settings::Migration),
        Box::new(m20261102_000090_journal_uuid_uniqueness::Migration),
        Box::new(m20261103_000091_tenant_identity_indexes::Migration),
        Box::new(m20261117_000092_delivery_claim_tokens::Migration),
        Box::new(m20261117_000093_settings_claim_fences::Migration),
        Box::new(m20261127_000094_artifact_deployment_readiness::Migration),
        Box::new(m20261127_000095_artifact_selection_generation::Migration),
        Box::new(m20261127_000096_registry_release_authority::Migration),
        Box::new(m20261127_000097_operational_maintenance_authority::Migration),
        Box::new(m20261127_000098_registry_platform_lock_order::Migration),
        Box::new(m20261127_000099_registry_release_fk_fences::Migration),
        Box::new(m20261127_000100_registry_request_fk_fences::Migration),
        Box::new(m20261127_000101_registry_authority_witness_integrity::Migration),
        Box::new(m20261127_000102_security_epoch_integrity::Migration),
        Box::new(m20261127_000103_artifact_http_effect_receipts::Migration),
        Box::new(m20261127_000104_lifecycle_cursor_integrity::Migration),
        Box::new(m20261127_000105_static_intent_authority_generation::Migration),
        Box::new(m20261128_000106_security_receipt_key_fence::Migration),
        Box::new(m20261128_000107_activation_fence_integrity::Migration),
        Box::new(m20261201_000218_require_registry_witness_effect::Migration),
        Box::new(m20261201_000220_fence_all_activation_scopes::Migration),
        Box::new(m20261201_000224_require_sealed_permission_registration::Migration),
        Box::new(m20261202_000225_require_registry_release_owner_fence::Migration),
        Box::new(m20261208_000226_bind_transition_rollback_receipts::Migration),
        Box::new(m20261208_000227_fence_blob_gc_retention_admission::Migration),
        Box::new(m20261208_000228_preserve_blob_gc_revision_authority::Migration),
        Box::new(m20261208_000229_reserve_private_object_keys::Migration),
        Box::new(m20261208_000230_snapshot_physical_key_authority::Migration),
        Box::new(m20261208_000231_guard_snapshot_copy_intent_identity::Migration),
        Box::new(m20261208_000232_object_migration_physical_keys::Migration),
        Box::new(m20261208_000233_blob_generation_authority::Migration),
        Box::new(m20261208_000234_bind_node_claim_payload_generation::Migration),
        Box::new(m20261208_000235_bind_blob_gc_generation::Migration),
        Box::new(m20261208_000236_prepare_legacy_blob_copies::Migration),
        Box::new(m20261208_000237_artifact_storage_cutover_drain::Migration),
        Box::new(m20261208_000238_legacy_cas_effect_journal::Migration),
        Box::new(m20261208_000239_legacy_cas_worker_identity::Migration),
        Box::new(m20261208_000240_legacy_cas_reconciliation::Migration),
        Box::new(m20261208_000241_legacy_cas_worker_shutdown::Migration),
        Box::new(m20261208_000242_legacy_cas_credential_fence::Migration),
        Box::new(m20261208_000300_native_candidate_build_inputs::Migration),
        Box::new(m20261208_000301_storage_principal_registry::Migration),
        Box::new(m20261208_000302_storage_credential_issuance::Migration),
        Box::new(m20261208_000303_storage_credential_dispatch::Migration),
        Box::new(m20261209_000001_native_candidate_build_leases::Migration),
        Box::new(m20261210_000001_native_candidate_lease_renewals::Migration),
        Box::new(m20261212_000304_snapshot_scan_cursors::Migration),
        Box::new(m20261212_000305_restore_cancel_before_copy::Migration),
        Box::new(m20261212_000306_snapshot_collection_create_identity::Migration),
        Box::new(m20261212_000307_snapshot_put_effects::Migration),
        Box::new(m20261212_000308_snapshot_put_reconciliation::Migration),
        Box::new(m20261212_000309_restore_cancellation_drain::Migration),
        Box::new(m20261212_000310_abandoned_restore_keys::Migration),
        Box::new(m20261212_000311_restore_cleanup_authorizations::Migration),
        Box::new(m20261212_000312_restore_cleanup_absence::Migration),
        Box::new(m20261212_000313_restore_cleanup_finalization::Migration),
        Box::new(m20261212_000314_restore_delete_effects::Migration),
        Box::new(m20261212_000315_restore_delete_reconciliation::Migration),
        Box::new(m20261212_000316_restore_version_attempts::Migration),
        Box::new(m20261212_000317_restore_version_history::Migration),
        Box::new(m20261212_000318_restore_version_issuances::Migration),
        Box::new(m20261212_000319_storage_principal_purposes::Migration),
        Box::new(m20261212_000320_storage_principal_history::Migration),
        Box::new(m20261212_000321_storage_principal_registration_mirror::Migration),
        Box::new(m20261212_000322_storage_principal_changes::Migration),
        Box::new(m20261212_000323_storage_principal_change_fence::Migration),
        Box::new(m20261213_000324_native_predecessor_drains::Migration),
        Box::new(m20261214_000325_native_drain_authorizations::Migration),
        Box::new(m20261214_000326_native_launch_authorizations::Migration),
        Box::new(m20261214_000327_native_launch_boot::Migration),
        Box::new(m20261214_000328_native_worker_admissions::Migration),
        Box::new(m20261214_000329_native_traffic_authorizations::Migration),
        Box::new(m20261214_000330_native_ingress_authorizations::Migration),
        Box::new(m20261214_000331_native_ingress_observations::Migration),
        Box::new(m20261214_000332_native_serving_leases::Migration),
        Box::new(m20261214_000333_native_drain_decision_expiry::Migration),
        Box::new(m20261214_000334_native_serving_activations::Migration),
        Box::new(m20261214_000335_native_activation_continuity::Migration),
        Box::new(m20261219_000336_rollout_hold_operation_index::Migration),
        Box::new(m20261219_000337_fence_data_object_gc_retention::Migration),
        Box::new(m20261223_000338_publication_receipt_revision::Migration),
        Box::new(m20261223_000339_artifact_security_state_integrity::Migration),
        Box::new(m20261223_000340_artifact_queue_drain_receipts::Migration),
        Box::new(m20261223_000341_delivery_lease_retry_authority::Migration),
        Box::new(m20261223_000342_schedule_running_binding_index::Migration),
        Box::new(m20261223_000343_native_intake_rowid_guard::Migration),
        Box::new(m20261224_000344_registry_review_revisions::Migration),
        Box::new(m20261224_000345_registry_attachment_receipt_witness::Migration),
        Box::new(m20261224_000346_author_signature_attachment_witness::Migration),
        Box::new(m20261224_000347_registry_staged_evidence_witness::Migration),
        Box::new(m20261224_000348_registry_stage_approval_witness::Migration),
        Box::new(m20261224_000349_registry_validation_job_claims::Migration),
        Box::new(m20261224_000350_registry_decision_receipts::Migration),
        Box::new(m20261224_000351_registry_command_receipts::Migration),
        Box::new(m20261224_000352_module_build_execution_fence::Migration),
        Box::new(m20261225_000353_module_build_settlement::Migration),
        Box::new(m20261225_000354_native_module_grants::Migration),
        Box::new(m20261226_000355_registry_request_id_width::Migration),
        Box::new(m20261226_000356_native_server_publications::Migration),
        Box::new(m20261227_000357_native_release_admissions::Migration),
        Box::new(m20261227_000358_native_owner_assignments::Migration),
        Box::new(m20261227_000359_native_server_publication_intents::Migration),
        Box::new(m20261227_000360_native_release_bundle_intents::Migration),
        Box::new(m20261227_000361_native_release_install_grants::Migration),
        Box::new(m20261227_000362_registry_external_oci_identity::Migration),
        Box::new(m20261228_000363_artifact_private_write_reservations_index::Migration),
        Box::new(m20261228_000364_direct_write_reconciliation::Migration),
        Box::new(m20270102_000365_static_settings_schema_archive::Migration),
        Box::new(m20270102_000366_static_settings_schema_identity::Migration),
    ]
}

/// Test-only host prerequisite for the full SQLite Modules migration chain.
/// Production composition creates this table through the platform migrator.
/// Keep it empty: absence of the active head must never grant build authority.
#[cfg(any(test, feature = "test-support"))]
pub async fn install_sqlite_platform_state_fixture(
    db: &sea_orm::DatabaseConnection,
) -> Result<(), sea_orm::DbErr> {
    use sea_orm::{ConnectionTrait, DbBackend, DbErr};
    if db.get_database_backend() != DbBackend::Sqlite {
        return Err(DbErr::Custom(
            "platform state fixture requires SQLite".into(),
        ));
    }
    db.execute_unprepared(
        "CREATE TABLE platform_state (
            id TEXT PRIMARY KEY NOT NULL,
            revision BIGINT NOT NULL DEFAULT 1,
            manifest_json JSON NOT NULL,
            manifest_hash TEXT NOT NULL,
            updated_by TEXT,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
    )
    .await?;
    Ok(())
}

fn artifact_data_storage_table(table: &str) -> Result<&str, sea_orm::DbErr> {
    match table {
        "module_artifact_data"
        | "module_artifact_data_objects"
        | "module_artifact_data_indexes"
        | "module_artifact_data_index_contracts" => Ok(table),
        _ => Err(sea_orm::DbErr::Migration(
            "Unsupported artifact namespace storage table".into(),
        )),
    }
}

/// Serialize mutable metadata writes with the namespace root. Verified and
/// purged instances cannot be changed by a cached broker or maintenance copier.
pub(crate) async fn protect_artifact_data_namespace_writes(
    manager: &sea_orm_migration::SchemaManager<'_>,
    table: &str,
) -> Result<(), sea_orm::DbErr> {
    use sea_orm::ConnectionTrait;

    use crate::backend::SupportedBackend;
    let table = artifact_data_storage_table(table)?;
    let backend = SupportedBackend::new(manager.get_database_backend())?;
    let statements = match backend {
        SupportedBackend::Postgres => vec![format!(
            "CREATE FUNCTION {table}_namespace_write_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN
               IF TG_OP = 'DELETE' THEN
                 PERFORM 1 FROM module_artifact_data_namespaces namespace
                  WHERE namespace.tenant_id = OLD.tenant_id AND namespace.data_owner_id = OLD.data_owner_id
                    AND namespace.namespace_instance_id = OLD.namespace_instance_id
                    AND namespace.state IN ('staging', 'serving', 'purged') FOR UPDATE;
                 IF NOT FOUND THEN
                   RAISE EXCEPTION 'Artifact data namespace is sealed' USING ERRCODE = '23514';
                 END IF;
                 RETURN OLD;
               END IF;
               IF TG_OP = 'UPDATE' AND ROW(NEW.tenant_id, NEW.data_owner_id, NEW.namespace_instance_id)
                  IS DISTINCT FROM ROW(OLD.tenant_id, OLD.data_owner_id, OLD.namespace_instance_id) THEN
                 RAISE EXCEPTION 'Artifact data namespace binding is immutable' USING ERRCODE = '23514';
               END IF;
               PERFORM 1 FROM module_artifact_data_namespaces namespace
                WHERE namespace.tenant_id = NEW.tenant_id AND namespace.data_owner_id = NEW.data_owner_id
                  AND namespace.namespace_instance_id = NEW.namespace_instance_id
                  AND namespace.state IN ('staging', 'serving') AND namespace.purged_at IS NULL FOR UPDATE;
               IF NOT FOUND THEN
                 RAISE EXCEPTION 'Artifact data namespace is not writable' USING ERRCODE = '23514';
               END IF;
               RETURN NEW;
             END $$"
        ), format!(
            "CREATE TRIGGER {table}_namespace_write BEFORE INSERT OR UPDATE OR DELETE ON {table}
             FOR EACH ROW EXECUTE FUNCTION {table}_namespace_write_guard()"
        )],
        SupportedBackend::Sqlite => ["INSERT", "UPDATE", "DELETE"].into_iter().map(|operation| {
            let row = if operation == "DELETE" { "OLD" } else { "NEW" };
            let states = if operation == "DELETE" {
                "namespace.state IN ('staging', 'serving', 'purged')"
            } else {
                "namespace.state IN ('staging', 'serving') AND namespace.purged_at IS NULL"
            };
            let binding = if operation == "UPDATE" {
                " OR NEW.tenant_id IS NOT OLD.tenant_id OR NEW.data_owner_id IS NOT OLD.data_owner_id
                    OR NEW.namespace_instance_id IS NOT OLD.namespace_instance_id"
            } else { "" };
            format!(
                "CREATE TRIGGER {table}_namespace_write_{} BEFORE {operation} ON {table}
                 WHEN NOT EXISTS (SELECT 1 FROM module_artifact_data_namespaces namespace
                   WHERE namespace.tenant_id = {row}.tenant_id AND namespace.data_owner_id = {row}.data_owner_id
                     AND namespace.namespace_instance_id = {row}.namespace_instance_id
                     AND {states}){binding}
                 BEGIN SELECT RAISE(ABORT, 'Artifact data namespace is not writable'); END",
                operation.to_ascii_lowercase()
            )
        }).collect(),
    };
    for statement in statements {
        manager
            .get_connection()
            .execute_unprepared(&statement)
            .await?;
    }
    Ok(())
}

pub(crate) async fn drop_artifact_data_namespace_write_guard(
    manager: &sea_orm_migration::SchemaManager<'_>,
    table: &str,
) -> Result<(), sea_orm::DbErr> {
    use sea_orm::ConnectionTrait;

    use crate::backend::SupportedBackend;
    let table = artifact_data_storage_table(table)?;
    // SQLite drops table-owned triggers with the table; PostgreSQL also needs
    // the function removed after its table and trigger have been dropped.
    if SupportedBackend::new(manager.get_database_backend())? == SupportedBackend::Postgres {
        manager
            .get_connection()
            .execute_unprepared(&format!("DROP FUNCTION {table}_namespace_write_guard()"))
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, Statement};
    use sea_orm_migration::prelude::*;

    struct NativeLaunchUpgrade;

    #[async_trait::async_trait]
    impl MigratorTrait for NativeLaunchUpgrade {
        fn migrations() -> Vec<Box<dyn MigrationTrait>> {
            super::migrations()
                .into_iter()
                .filter(|migration| {
                    matches!(
                        migration.name(),
                        "m20261214_000326_native_launch_authorizations"
                            | "m20261214_000327_native_launch_boot"
                    )
                })
                .collect()
        }
    }

    #[tokio::test]
    async fn sqlite_native_launch_boot_upgrade_preserves_existing_dispatch() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        verify_native_launch_boot_upgrade(&db, "TEXT").await;
    }

    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_native_launch_boot_upgrade_preserves_existing_dispatch() {
        let mut options = ConnectOptions::new(
            std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").expect("test database URL"),
        );
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false);
        let db = Database::connect(options).await.unwrap();
        let schema = format!("native_boot_upgrade_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET search_path TO {schema}"
        ))
        .await
        .unwrap();
        verify_native_launch_boot_upgrade(&db, "UUID").await;
        db.execute_unprepared(&format!("RESET search_path; DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    async fn verify_native_launch_boot_upgrade(db: &DatabaseConnection, uuid: &str) {
        // Only the predecessor identity foreign key is needed by the owner
        // table in this upgrade fixture. Apply the real registered migrations.
        db.execute_unprepared(&format!(
            "CREATE TABLE module_static_native_predecessor_drains (
                rollout_id {uuid}, node_id TEXT, role TEXT, PRIMARY KEY (rollout_id, node_id, role)
             );
             INSERT INTO module_static_native_predecessor_drains VALUES
                ('00000000-0000-0000-0000-000000000001', 'node', 'monolith')"
        ))
        .await
        .unwrap();
        NativeLaunchUpgrade::up(db, Some(1)).await.unwrap();
        let table = "module_static_native_launch_authorizations";
        assert!(
            !SchemaManager::new(db)
                .has_column(table, "booted_pid")
                .await
                .unwrap()
        );

        let digest = format!("sha256:{}", "a".repeat(64));
        db.execute_unprepared(&format!(
            "INSERT INTO {table} (rollout_id, node_id, role, launch_plan_digest,
                signed_evidence_digest, request_digest, idempotency_key, actor_id,
                trace_id, correlation_id, expires_at, dispatch_key, dispatch_actor_id,
                dispatch_expires_at)
             VALUES ('00000000-0000-0000-0000-000000000001', 'node', 'monolith',
                '{digest}', '{digest}', '{digest}', '00000000-0000-0000-0000-000000000002',
                '00000000-0000-0000-0000-000000000003', 'trace',
                '00000000-0000-0000-0000-000000000004', '2026-12-14T00:02:00+00:00',
                '00000000-0000-0000-0000-000000000005', '00000000-0000-0000-0000-000000000006',
                '2026-12-14T00:00:15+00:00')"
        ))
        .await
        .unwrap();
        NativeLaunchUpgrade::up(db, None).await.unwrap();
        NativeLaunchUpgrade::up(db, None).await.unwrap();
        let row = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                format!(
                    "SELECT CAST(dispatch_key AS TEXT) AS dispatch FROM {table}
                     WHERE booted_pid IS NULL AND booted_at IS NULL"
                ),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<String>("", "dispatch").unwrap(),
            "00000000-0000-0000-0000-000000000005",
        );
        for invalid in [
            "booted_pid = 42",
            "booted_at = '2026-12-14T00:00:04+00:00'",
            "booted_pid = 0, booted_at = '2026-12-14T00:00:04+00:00'",
            "booted_pid = 4294967296, booted_at = '2026-12-14T00:00:04+00:00'",
            "booted_pid = 42, booted_at = '2026-12-14T00:00:15+00:00'",
            "booted_pid = 42, booted_at = '2026-12-14T00:00:04+00:00',
             dispatch_key = NULL, dispatch_actor_id = NULL, dispatch_expires_at = NULL",
        ] {
            assert!(
                db.execute_unprepared(&format!("UPDATE {table} SET {invalid}"))
                    .await
                    .is_err(),
                "accepted invalid boot record: {invalid}"
            );
        }
        assert_eq!(
            db.execute_unprepared(&format!(
                "UPDATE {table} SET booted_pid = 42, booted_at = '2026-12-14T00:00:04+00:00'"
            ))
            .await
            .unwrap()
            .rows_affected(),
            1
        );
    }

    /// Registration order is the apply order on fresh databases, and the
    /// `m<date>_<ordinal>_<name>` identity is what the platform records as
    /// applied. Keep both machine-checkable: names strictly lexically
    /// increasing in registration order (so the list reads in apply order)
    /// and reject new duplicate ordinals. Three already-registered identities
    /// use ordinal 000001 on distinct dates. Renaming them would change the
    /// applied migration keys, so pin exactly those identities, not a general
    /// exception for duplicated ordinals or a date-only uniqueness rule.
    #[test]
    fn migration_registration_is_lexically_ordered_with_no_new_ordinal_collisions() {
        let names = super::migrations()
            .iter()
            .map(|migration| migration.name().to_string())
            .collect::<Vec<_>>();
        assert!(
            names.windows(2).all(|pair| pair[0] < pair[1]),
            "migration registration order must be lexically increasing: {names:?}"
        );
        let mut by_ordinal = BTreeMap::<&str, Vec<&str>>::new();
        for name in &names {
            let ordinal = name
                .split('_')
                .nth(1)
                .expect("migration names carry an ordinal segment");
            by_ordinal.entry(ordinal).or_default().push(name);
        }
        by_ordinal.retain(|_, names| names.len() > 1);
        assert_eq!(
            by_ordinal,
            BTreeMap::from([(
                "000001",
                vec![
                    "m20260711_000001_module_artifact_installations",
                    "m20261209_000001_native_candidate_build_leases",
                    "m20261210_000001_native_candidate_lease_renewals",
                ]
            )]),
            "new ordinal collisions change the migration registration contract"
        );
    }
}
