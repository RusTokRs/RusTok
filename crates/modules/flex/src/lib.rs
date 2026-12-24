//! # flex
//!
//! Flex custom fields and metadata runtime for RusToK.
//!
//! Flex capability contracts shared across attached and standalone modes.
//! Extracted from `apps/server` as part of Phase 4.5 and formalized as a
//! capability-only runtime module during Phase 4.6.

#[cfg(feature = "attached")]
pub mod attached;
#[cfg(feature = "attached")]
mod attached_values_port;
#[cfg(feature = "attached")]
mod generic_attached_port;
#[cfg(feature = "attached")]
pub use attached_values_port::{
    in_process_attached_values_read_port, in_process_attached_values_transaction_port,
};
#[cfg(feature = "attached")]
pub use generic_attached_port::{
    in_process_generic_attached_values_transaction_port,
    in_process_registered_generic_attached_values_transaction_port,
};
#[cfg(feature = "attached")]
pub mod attached_definitions;
#[cfg(feature = "attached")]
pub mod attached_field_policy;
#[cfg(feature = "attached")]
mod attached_field_read;
#[cfg(feature = "attached")]
pub mod attached_storage;
#[cfg(feature = "attached")]
pub mod attached_translation;
#[cfg(feature = "attached")]
pub mod attached_translation_changes;
#[cfg(feature = "attached")]
pub mod attached_translation_guard;
#[cfg(feature = "attached")]
pub mod attached_translation_policy_target;
#[cfg(feature = "attached")]
pub mod attached_translation_progress_target;
#[cfg(feature = "attached")]
pub mod attached_translation_storage;
#[cfg(feature = "attached")]
pub mod attached_translation_target;
#[cfg(feature = "migrations")]
pub mod cache_generation;
#[cfg(feature = "attached")]
pub mod entity_type;
#[cfg(feature = "attached")]
pub mod errors;
#[cfg(feature = "server")]
pub mod events;
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "attached")]
pub mod orchestration;
#[cfg(feature = "attached")]
pub mod parsing;
#[cfg(feature = "attached")]
mod product_schema_read;
#[cfg(feature = "attached")]
pub mod registry;
#[cfg(feature = "server")]
pub mod rest;
#[cfg(feature = "attached")]
mod schema_transaction;
#[cfg(feature = "server")]
pub mod schema_translation;
#[cfg(feature = "server")]
pub mod schema_translation_changes;
#[cfg(feature = "server")]
pub mod schema_translation_fields;
#[cfg(feature = "server")]
pub mod schema_translation_progress_target;
#[cfg(feature = "server")]
pub mod schema_translation_target;
#[cfg(feature = "server")]
pub mod standalone;
#[cfg(feature = "server")]
pub mod standalone_field_policy;
#[cfg(feature = "server")]
pub mod standalone_translation;
#[cfg(feature = "server")]
pub mod standalone_translation_changes;
#[cfg(feature = "server")]
pub mod standalone_translation_policy_target;
#[cfg(feature = "server")]
pub mod standalone_translation_progress_target;
#[cfg(feature = "server")]
pub mod standalone_translation_target;

#[cfg(feature = "attached")]
pub use attached_field_read::FlexAttachedFieldReadService;
#[cfg(feature = "attached")]
pub use flex_ports::{
    FlexAttachedFieldPolicyReadPort, FlexAttachedSchema, FlexAttachedSchemaReadPort,
    FlexVersionedAttachedSchema, FlexVersionedAttachedSchemaReadPort,
};
#[cfg(feature = "server")]
pub use module::FlexModule;
#[cfg(feature = "attached")]
pub use product_schema_read::FlexProductSchemaReadService;
#[cfg(feature = "attached")]
pub use rustok_api::impl_field_definition_source;
#[cfg(feature = "attached")]
pub use schema_transaction::in_process_generic_schema_transaction_port;

#[cfg(feature = "attached")]
pub use attached::{
    AttachedEntityRef, AttachedPayloadResolutionInput, PreparedAttachedValuesWrite,
    delete_attached_localized_values, load_exact_locale_values, load_localized_values_by_locale,
    merge_donor_flex_metadata, merge_reserved_donor_metadata, merge_reserved_donor_patch,
    persist_localized_values, prepare_attached_values_create, prepare_attached_values_update,
    prepare_attached_values_update_from_values, prepare_donor_attached_values_create,
    prepare_donor_attached_values_update, prepare_donor_attached_values_update_from_values,
    resolve_attached_payload, resolve_attached_payload_from_values, resolve_attached_payloads,
    split_donor_metadata,
};
#[cfg(feature = "attached")]
pub use attached_definitions::{
    GENERIC_ATTACHED_FIELD_DEFINITIONS_TABLE, GenericAttachedFieldDefinitionService,
    MAX_GENERIC_ATTACHED_FIELDS_PER_TENANT, load_generic_attached_schema,
};
#[cfg(feature = "attached")]
pub use attached_field_policy::{
    FLEX_ATTACHED_FIELD_POLICIES_TABLE, FlexAttachedFieldPolicy, FlexAttachedFieldPolicyError,
    FlexAttachedFieldPolicyResolution, FlexAttachedFieldPolicyResolver,
    FlexAttachedFieldPolicyResult, FlexAttachedFieldPolicyStore, FlexDataClassification,
    delete_attached_field_policy, resolve_attached_field_policies,
    resolve_attached_field_policy_resolutions, upsert_attached_field_policy,
};
#[cfg(feature = "attached")]
pub use attached_storage::{
    GENERIC_ATTACHED_VALUES_TABLE, delete_generic_attached_values,
    load_generic_attached_shared_values, persist_generic_attached_shared_values,
    persist_prepared_generic_attached_values, prepare_generic_attached_values_update,
    resolve_generic_attached_values,
};
#[cfg(feature = "attached")]
pub use attached_translation::{
    FlexAttachedTranslationError, FlexAttachedTranslationExactLocaleApply,
    FlexAttachedTranslationExactLocaleApplyReceipt, FlexAttachedTranslationExactLocaleSnapshot,
    FlexAttachedTranslationExactProgress, FlexAttachedTranslationLeaf,
    FlexAttachedTranslationLeafSnapshot, FlexAttachedTranslationOperationContext,
    FlexAttachedTranslationOwnerPort, FlexAttachedTranslationProgressOwnerPort,
    FlexAttachedTranslationResourcePage, FlexAttachedTranslationResult,
    FlexAttachedTranslationTargetValue, MAX_FLEX_ATTACHED_TRANSLATION_RESOURCE_PAGE,
    flex_attached_translation_field_eligible, validate_flex_attached_translation_entity_type,
    validate_flex_attached_translation_locale_pair,
    validate_flex_attached_translation_resource_page,
};
#[cfg(feature = "attached")]
pub use attached_translation_changes::{
    FLEX_ATTACHED_TRANSLATION_CHANGE_JOURNAL_TABLE, FLEX_ATTACHED_TRANSLATION_RESOURCE_STATE_TABLE,
    FlexAttachedTranslationChangeLifecycle, FlexAttachedTranslationChangeOwnerPort,
    FlexAttachedTranslationChangeReader, FlexAttachedTranslationChangeRecord,
    MAX_FLEX_ATTACHED_TRANSLATION_CHANGE_PAGE, flex_attached_translation_deleted_revision,
    record_flex_attached_translation_deleted_in_tx, validate_flex_attached_translation_change_page,
};
#[cfg(feature = "attached")]
pub use attached_translation_guard::{
    FlexAttachedTranslationSchemaLease, load_attached_translation_schema_in,
    lock_attached_translation_schema_in_tx, lock_field_definition_generation_in_tx,
};
#[cfg(feature = "attached")]
pub use attached_translation_policy_target::FlexAttachedTranslationPolicyTargetProvider;
#[cfg(feature = "attached")]
pub use attached_translation_progress_target::FlexAttachedTranslationProgressTargetProvider;
#[cfg(feature = "attached")]
pub use attached_translation_storage::{
    FlexAttachedLocalizedValuesByEntity, FlexAttachedTranslationResourceRevisionsByEntity,
    MAX_ATTACHED_TRANSLATION_STORAGE_BATCH, load_attached_translation_localized_values,
    load_attached_translation_resource_revisions,
};
#[cfg(feature = "attached")]
pub use attached_translation_target::FlexAttachedTranslationTargetProvider;
#[cfg(feature = "attached")]
pub use entity_type::{
    ACCOUNTING_DOCUMENT_ENTITY_TYPE, MAX_FLEX_ENTITY_TYPE_BYTES, ORDER_ENTITY_TYPE,
    PRODUCT_ENTITY_TYPE, TAXONOMY_CATEGORY_ENTITY_TYPE, TOPIC_ENTITY_TYPE, USER_ENTITY_TYPE,
    is_valid_flex_entity_type, normalize_flex_entity_type,
};
#[cfg(feature = "attached")]
pub use errors::{FlexMappedError, FlexMappedErrorKind, map_flex_error};
#[cfg(feature = "attached")]
pub use orchestration::{
    FieldDefinitionCachePort, create_field_definition, deactivate_field_definition,
    find_field_definition, invalidate_field_definition_cache, list_field_definitions,
    list_field_definitions_with_cache, reorder_field_definitions, update_field_definition,
};
#[cfg(feature = "attached")]
pub use parsing::{FieldDefinitionsConfigParseError, parse_field_definitions_config};
#[cfg(feature = "attached")]
pub use registry::{
    CreateFieldDefinitionCommand, FieldDefRegistry, FieldDefinitionError, FieldDefinitionService,
    FieldDefinitionSource, FieldDefinitionView, FieldDefinitionViewSource,
    UpdateFieldDefinitionCommand, field_definition_cache_invalidation_target,
    field_definition_created_event, field_definition_deleted_event,
    field_definition_description_json, field_definition_from_source, field_definition_label_json,
    field_definition_position_or_next, field_definition_type_name, field_definition_updated_event,
    field_definition_validation_json, validate_field_definition_create,
    validate_field_definition_key, validate_field_definition_reorder_coverage,
    validate_field_definition_reorder_request,
};
#[cfg(feature = "server")]
pub use rest::{
    CreateFlexEntryRequest, CreateFlexSchemaRequest, DeleteFlexResponse, FlexEntryResponse,
    FlexSchemaResponse, UpdateFlexEntryRequest, UpdateFlexSchemaRequest,
};
#[cfg(feature = "server")]
pub use schema_translation::{
    FlexSchemaTranslationError, FlexSchemaTranslationExactLocaleApply,
    FlexSchemaTranslationExactLocaleApplyReceipt, FlexSchemaTranslationExactLocaleSnapshot,
    FlexSchemaTranslationExactProgress, FlexSchemaTranslationLeaf,
    FlexSchemaTranslationLeafSnapshot, FlexSchemaTranslationOperationContext,
    FlexSchemaTranslationOwnerPort, FlexSchemaTranslationProgressOwnerPort,
    FlexSchemaTranslationResourcePage, FlexSchemaTranslationResult,
    FlexSchemaTranslationTargetValue, MAX_FLEX_SCHEMA_TRANSLATION_RESOURCE_PAGE,
    flex_schema_translation_leaf_required, validate_flex_schema_translation_locale_pair,
    validate_flex_schema_translation_resource_page,
};
#[cfg(feature = "server")]
pub use schema_translation_changes::{
    FlexSchemaTranslationChangeLifecycle, FlexSchemaTranslationChangeOwnerPort,
    FlexSchemaTranslationChangeRecord, MAX_FLEX_SCHEMA_TRANSLATION_CHANGE_PAGE,
    flex_schema_translation_deleted_revision, record_flex_schema_translation_change_in_tx,
};
#[cfg(feature = "server")]
pub use schema_translation_fields::{
    apply_schema_definition_translation_targets, schema_definition_translation_exact_values,
    schema_definition_translation_leaves, schema_definition_translation_locales,
};
#[cfg(feature = "server")]
pub use schema_translation_progress_target::FlexSchemaTranslationProgressTargetProvider;
#[cfg(feature = "server")]
pub use schema_translation_target::FlexSchemaTranslationTargetProvider;
#[cfg(feature = "server")]
pub use standalone::{
    CreateFlexEntryCommand, CreateFlexSchemaCommand, FlexEntryView, FlexSchemaView,
    FlexStandaloneService, StandaloneEntryViewSource, StandaloneSchemaTranslationSource,
    StandaloneSchemaViewSource, UpdateFlexEntryCommand, UpdateFlexSchemaCommand,
    build_standalone_custom_fields_schema, create_entry, create_entry_with_event, create_schema,
    create_schema_with_event, delete_entry, delete_entry_with_event, delete_schema,
    delete_schema_with_event, effective_standalone_entry_data, find_entry, find_schema,
    list_entries, list_schemas, merge_standalone_entry_patch,
    normalize_and_validate_standalone_entry, parse_standalone_fields_config,
    serialize_standalone_fields_config, split_standalone_entry_data,
    standalone_entry_view_from_source, standalone_localized_field_keys,
    standalone_schema_view_from_source, update_entry, update_entry_with_event, update_schema,
    update_schema_with_event, validate_create_entry_command, validate_create_schema_command,
    validate_optional_standalone_uuid, validate_standalone_uuid, validate_update_entry_command,
    validate_update_schema_command,
};
#[cfg(feature = "server")]
pub use standalone_field_policy::{
    FLEX_STANDALONE_FIELD_POLICIES_TABLE, FlexStandaloneFieldPolicy,
    FlexStandaloneFieldPolicyError, FlexStandaloneFieldPolicyResolution,
    FlexStandaloneFieldPolicyResolver, FlexStandaloneFieldPolicyResult,
    FlexStandaloneFieldPolicyStore, delete_standalone_field_policy,
    resolve_standalone_field_policies, resolve_standalone_field_policy_resolutions,
    upsert_standalone_field_policy,
};
#[cfg(feature = "server")]
pub use standalone_translation::{
    FlexStandaloneTranslationError, FlexStandaloneTranslationExactLocaleApply,
    FlexStandaloneTranslationExactLocaleApplyReceipt, FlexStandaloneTranslationExactLocaleSnapshot,
    FlexStandaloneTranslationExactProgress, FlexStandaloneTranslationLeaf,
    FlexStandaloneTranslationLeafSnapshot, FlexStandaloneTranslationOperationContext,
    FlexStandaloneTranslationOwnerPort, FlexStandaloneTranslationProgressOwnerPort,
    FlexStandaloneTranslationResourcePage, FlexStandaloneTranslationResult,
    FlexStandaloneTranslationTargetValue, MAX_FLEX_STANDALONE_TRANSLATION_RESOURCE_PAGE,
    flex_standalone_translation_field_eligible, validate_flex_standalone_translation_locale_pair,
    validate_flex_standalone_translation_resource_page,
};
#[cfg(feature = "server")]
pub use standalone_translation_changes::{
    FLEX_STANDALONE_TRANSLATION_CHANGE_JOURNAL_TABLE,
    FLEX_STANDALONE_TRANSLATION_RESOURCE_STATE_TABLE, FlexStandaloneTranslationChangeLifecycle,
    FlexStandaloneTranslationChangeOwnerPort, FlexStandaloneTranslationChangeReader,
    FlexStandaloneTranslationChangeRecord, MAX_FLEX_STANDALONE_TRANSLATION_CHANGE_PAGE,
    validate_page as validate_flex_standalone_translation_change_page,
};
#[cfg(feature = "server")]
pub use standalone_translation_policy_target::FlexStandaloneTranslationPolicyTargetProvider;
#[cfg(feature = "server")]
pub use standalone_translation_progress_target::FlexStandaloneTranslationProgressTargetProvider;
#[cfg(feature = "server")]
pub use standalone_translation_target::FlexStandaloneTranslationTargetProvider;

#[cfg(feature = "server")]
pub use events::{
    flex_entry_created_event, flex_entry_deleted_event, flex_entry_updated_event,
    flex_schema_created_event, flex_schema_deleted_event, flex_schema_updated_event,
};

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;
