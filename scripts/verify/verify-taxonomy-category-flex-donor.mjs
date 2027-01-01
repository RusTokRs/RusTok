import fs from 'node:fs';
import path from 'node:path';

function read(file) {
  return fs.readFileSync(file, 'utf8');
}

function requireAll(file, snippets) {
  const content = read(file);
  for (const snippet of snippets) {
    if (!content.includes(snippet)) {
      throw new Error(`${file} is missing required CAT-4 contract: ${snippet}`);
    }
  }
  return content;
}

function requireOrdered(label, source, snippets) {
  let previous = -1;
  for (const snippet of snippets) {
    const index = source.indexOf(snippet, previous + 1);
    if (index <= previous) {
      throw new Error(`${label} must preserve the ordered CAT-4 boundary: ${snippet}`);
    }
    previous = index;
  }
}

function rustFiles(root) {
  const files = [];
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    const child = path.join(root, entry.name);
    if (entry.isDirectory()) {
      files.push(...rustFiles(child));
    } else if (entry.isFile() && entry.name.endsWith('.rs')) {
      files.push(child);
    }
  }
  return files;
}

requireAll('crates/modules/flex/src/entity_type.rs', [
  'flex_ports::valid_registered_donor(value)',
]);

requireAll('crates/modules/rustok-taxonomy/ports/src/lib.rs', [
  'pub const TAXONOMY_CATEGORY_ENTITY_TYPE: &str = "taxonomy.category";',
]);
requireAll('crates/modules/rustok-taxonomy/src/module.rs', [
  'registering_module_slug()',
  'entity_type: rustok_taxonomy_ports::TAXONOMY_CATEGORY_ENTITY_TYPE',
  'FlexDonorStorage::FlexValues',
]);
requireAll('crates/modules/flex/src/attached_definitions.rs', [
  'flex_attached_field_definitions',
  'pub struct GenericAttachedFieldDefinitionService',
  'impl FieldDefinitionService for GenericAttachedFieldDefinitionService',
  'Column::EntityType.eq(self.entity_type)',
]);

requireAll('crates/modules/flex/src/attached_storage.rs', [
  'flex_attached_values',
  'prepare_generic_attached_values_update',
  'persist_prepared_generic_attached_values',
  'resolve_generic_attached_values',
  'delete_generic_attached_values',
]);

requireAll('crates/modules/flex/src/migrations/m20260822_000001_create_generic_attached_donor_storage.rs', [
  'flex_attached_field_definitions',
  'flex_attached_values',
  'create_field_definition_cache_generation_trigger',
]);

requireAll('crates/modules/flex/src/graphql/runtime.rs', [
  'pub trait AttachedValuesGraphqlPort',
  'async fn resolve_values(',
  'async fn update_values(',
  'async fn delete_values(',
  'attached_values: Arc<dyn AttachedValuesGraphqlPort>',
]);

requireAll('crates/modules/flex/src/graphql/query.rs', [
  'async fn attached_values(',
  'Permission::FLEX_ENTRIES_READ',
  '&tenant.default_locale',
  '.resolve_values(',
]);

requireAll('crates/modules/flex/src/graphql/mutation.rs', [
  'async fn update_attached_values(',
  'Permission::FLEX_ENTRIES_UPDATE',
  '.update_values(',
  'async fn delete_attached_values(',
  'Permission::FLEX_ENTRIES_DELETE',
  '.delete_values(',
]);

requireAll('crates/modules/rustok-taxonomy/src/owner_identity.rs', [
  'pub async fn taxonomy_term_identity_exists',
  'taxonomy_term::Column::TenantId.eq(tenant_id)',
  'taxonomy_term::Column::Kind.eq(kind)',
]);

const categoryDelete = requireAll('crates/modules/rustok-taxonomy/src/category_delete.rs', [
  'pub use rustok_taxonomy_ports::TaxonomyCategoryDeleteCleanupPort;',
  'pub async fn delete_category_with_cleanup(',
]);
// The current owner splits transaction creation from the shared in-transaction
// deletion (used also by a module's caller-owned transaction).
const wrapperStart = categoryDelete.indexOf('async fn delete_category_with_cleanup_inner<E>(');
const leafStart = categoryDelete.indexOf('pub async fn delete_module_leaf_category_in_tx<E>(');
const deleteStart = categoryDelete.indexOf('async fn delete_category_in_tx<E>(');
if (!(wrapperStart >= 0 && wrapperStart < leafStart && leafStart < deleteStart)) {
  throw new Error('CAT-4 Category delete transaction boundaries are missing');
}
requireOrdered('Category owner transaction', categoryDelete.slice(wrapperStart, leafStart), [
  'self.database().begin().await',
  'delete_category_in_tx(',
  '&txn,',
  'cleanup,',
  '.await?;',
  'txn.commit().await.map_err(TaxonomyError::from)?;',
]);
requireOrdered('Caller-owned module leaf deletion', categoryDelete.slice(leafStart, deleteStart), [
  'txn: &DatabaseTransaction',
  'delete_category_in_tx(',
  'txn,',
  'cleanup,',
  '.await',
]);
const deleteBody = categoryDelete.slice(deleteStart);
requireOrdered('Category cleanup and deletion in the same transaction', deleteBody, [
  'txn: &DatabaseTransaction',
  'lock_category_hierarchy_writer_in_tx(txn, tenant_id).await?',
  'taxonomy_term::Column::Kind.eq(TaxonomyTermKind::Category)',
  '.lock_exclusive()',
  'record_translation_change_in_tx(',
  'cleanup.cleanup_in_tx(txn, tenant_id, category_id).await?;',
  'taxonomy_term::Entity::delete_many()',
  'taxonomy_term::Column::TenantId.eq(tenant_id)',
  'taxonomy_term::Column::Revision.eq(term.revision)',
  'delete_query.exec(txn).await',
  'deleted.rows_affected != 1',
  'media_deletion.finish_in_tx(txn).await?;',
]);
if (deleteBody.includes('txn.commit(') || deleteBody.includes('self.database().begin(')) {
  throw new Error('CAT-4 caller-owned delete helper must not open or commit a second transaction');
}

const fieldDefinitions = requireAll('apps/server/src/services/field_definition_registry_bootstrap.rs', [
  'registry_bootstrap_registers_taxonomy_category_reference_donor',
  'governed_registry_exposes_only_selected_donors_or_none_without_authority',
]);
requireOrdered('Selected Category definition registration', fieldDefinitions.slice(fieldDefinitions.indexOf('fn build_registry_with_admission(')), [
  'for descriptor in donors.iter()',
  'selection.contains(descriptor.owner)',
  'FlexDonorStorage::FlexValues',
  'GenericAttachedFieldDefinitionService::for_declared_donor(',
  '&descriptor',
  '.with_write_admission(admission.clone())',
  'registry.register_declared(descriptor, service)',
]);

requireAll('crates/modules/flex/ports/src/generic_attached.rs', [
  'pub struct FlexDonorRegistry',
  'pub trait FlexGenericAttachedValuesTransactionPort',
  'pub struct FlexGenericSchemaFence',
  'pub struct FlexGenericWriteProof',
  'DeleteDonor',
]);

const genericNative = requireAll('crates/modules/flex/src/generic_attached_port.rs', [
  'lock_field_definition_generation_in_tx',
  'persist_prepared_generic_attached_values',
  'record_flex_attached_translation_deleted_in_tx',
  'ensure_empty(tx, scope)',
]);
for (const marker of ['.begin(', '.commit(', '.rollback(']) {
  if (genericNative.includes(marker)) throw new Error(`native generic provider owns an independent transaction: ${marker}`);
}

requireAll('crates/modules/rustok-taxonomy/ports/src/category_owner.rs', [
  'pub trait TaxonomyCategoryDeleteCleanupPort<T: Sync, E>',
  'pub trait TaxonomyCategoryRevisionPort<T: Sync>',
  'verify_category_revision_batch',
  'verify_advanced',
]);

requireAll('crates/modules/rustok-taxonomy/src/services.rs', [
  'Category deletion requires the selected attached-capability cleanup command',
]);
requireAll('crates/modules/rustok-taxonomy/src/module_term_mutation.rs', [
  'Module Category deletion requires the selected attached-capability cleanup command',
]);

const selected = requireAll('apps/server/src/services/flex_attached_values.rs', [
  'update_registered_generic_values_in_tx',
  'resolve_registered_generic_values_with_port',
  'delete_registered_generic_values_in_tx',
  'pub struct FlexAttachedValuesGraphqlAdapter',
  'pub struct FlexTaxonomyCategoryDeleteCleanup',
  'pub struct CategoryFlexRuntime',
  'lock_schema_in_tx',
  'verify_category_revision_batch',
  'FlexGenericWriteKind::Update',
  'FlexGenericWriteKind::Clear',
  'FlexGenericWriteKind::DeleteDonor',
  'verify_advanced',
  'AttachedWriteAdmission::Serving(registry, donors)',
  'begin_governed_flex_write(db, registry, tenant_id, Some(owner), false).await?',
  'txn.commit().await?;',
  'Err(Error::NotFound)',
]);
for (const marker of ['delete_generic_attached_values(', 'persist_prepared_generic_attached_values(', 'rustok_taxonomy::lock_category_owner_revision_in_tx(']) {
  if (selected.includes(marker)) throw new Error(`host Category storage/revision bypass: ${marker}`);
}

const graphAdapter = selected.indexOf('impl flex::graphql::AttachedValuesGraphqlPort for FlexAttachedValuesGraphqlAdapter');
const updateStart = selected.indexOf('async fn update_values(', graphAdapter + 1);
const deleteValuesStart = selected.indexOf('async fn delete_values(', updateStart + 1);
if (!(graphAdapter >= 0 && graphAdapter < updateStart && updateStart < deleteValuesStart)) {
  throw new Error('CAT-4 serving attached-values admission boundaries are missing');
}
requireOrdered('Serving Category mutation uses lifecycle admission', selected.slice(updateStart, deleteValuesStart), [
  'let (txn, user) = self',
  '.write_admission',
  '.begin(&self.db, tenant_id, entity_type, entity_id)',
  'FlexAttachedValuesService::update_registered_generic_values_in_tx(',
  'txn,',
]);
const cleanupImpl = selected.indexOf('> for FlexTaxonomyCategoryDeleteCleanup');
const cleanupStart = selected.indexOf('async fn cleanup_in_tx(', cleanupImpl + 1);
const cleanupEnd = selected.indexOf('\n}\n', cleanupStart + 1);
if (!(cleanupImpl >= 0 && cleanupImpl < cleanupStart && cleanupStart < cleanupEnd)) {
  throw new Error('CAT-4 Flex cleanup implementation boundary is missing');
}
requireOrdered('Host Flex cleanup on owner transaction', selected.slice(cleanupImpl, cleanupEnd), [
  'txn: &DatabaseTransaction',
  'category_scope(tenant_id, category_id)',
  'self.storage',
  '.delete_donor_in_tx(txn, &scope)',
  'proof.verify(&scope, FlexGenericWriteKind::DeleteDonor, None)',
]);

requireAll('apps/server/src/graphql/schema.rs', [
  'FlexAttachedValuesGraphqlAdapter::new_governed(',
  'graphql_runtime_inputs.shared_get::<rustok_core::ModuleRegistry>()',
  '.with_category_runtime(graphql_runtime_inputs.shared_get())',
  'build_governed_field_def_registry(',
  'Arc::new(attached_values)',
]);
requireAll('apps/server/src/services/module_event_dispatcher.rs', [
  'in_process_registered_generic_attached_values_transaction_port',
  'in_process_taxonomy_category_revision_port',
  'FlexTaxonomyCategoryDeleteCleanup::new(',
  'storage.clone()',
  'in_process_product_taxonomy_port_with_cleanup',
]);
requireAll('apps/server/src/services/mod.rs', [
  'blog_category_delete_cleanup(',
  'cleanup,',
  'ServerFlexTaxonomyCategoryTranslationOwner::with_owner',
  'ServerFlexTaxonomyCategoryTranslationProgressOwner::with_owner',
]);
const distribution = read('crates/modules/rustok-distribution/src/lib.rs');
if (distribution.includes('extensions.insert(rustok_product::ports::ProductTaxonomyPortFactory(')) {
  throw new Error('Declaration-only Product factory must not bypass selected Category cleanup');
}
requireAll('apps/server/src/services/commerce_provider_runtime.rs', [
  'SharedProductTaxonomyPort', 'in_process_product_taxonomy_port_with_cleanup',
  'SharedTaxonomyCategoryDeleteCleanupPort',
]);
const product = requireAll('crates/modules/rustok-distribution/src/product_taxonomy_port.rs', [
  'category_cleanup',
  'selected Category cleanup participant is unavailable',
  'delete_module_leaf_category_in_tx',
]);
for (const marker of ['ProductCategoryFlexCleanup', 'flex::delete_generic_attached_values', 'flex::record_flex_attached_translation_deleted_in_tx']) {
  if (product.includes(marker)) throw new Error(`Product Category cleanup bypass: ${marker}`);
}
requireAll('apps/server/src/services/flex_attached_translation_owner.rs', [
  'category_owner',
  'verify_category_revision_batch',
  'verify_advanced',
]);
requireAll('apps/server/src/services/flex_attached_translation_progress_owner.rs', [
  'category_owner',
  'page.verify',
]);
requireAll('crates/modules/flex/tests/category_selected_contract.rs', [
  'selected_category_contract_sqlite',
  'selected_category_contract_postgres',
  'delete_module_leaf_category_in_tx',
  'delete_module_category_with_cleanup',
  'corrupt: true',
  "lifecycle='deleted'",
]);

const hostFixture = requireAll('apps/server/tests/taxonomy_category_flex_attached_postgres.rs', [
  'category_flex_transport_roundtrips_real_owner_and_hard_delete_cleans_values',
  'with_postgres_database(&url, &name',
  'let db = fixture.connection();',
  'Migrator::up(&db, None).await?',
  'FlexAttachedValuesGraphqlAdapter::new(db.clone(), Some(rustok_tenant::in_process_tenant_locale_policy_transaction_port()))',
  'tenant.locale_disabled',
  'flex.donor_locale_unavailable',
  'TaxonomyTermKind::Category',
  'TaxonomyTermKind::Tag',
  'other_tenant_id',
  '"مرحبا"',
  'delete_category_with_cleanup(',
  'FlexTaxonomyCategoryDeleteCleanup',
  'load_generic_attached_shared_values',
  'load_exact_locale_values',
]);

for (const forbidden of ['CREATE TABLE IF NOT EXISTS', 'TaxonomyModule.migrations()', 'FlexModule.migrations()', 'drop_postgres_database_if_exists']) {
  if (hostFixture.includes(forbidden)) {
    throw new Error(`CAT-4 host fixture must use exclusive ownership and canonical migrations: ${forbidden}`);
  }
}

requireAll('crates/modules/flex/tests/generic_attached_definitions.rs', [
  'generic_definition_service_is_tenant_scoped_and_reuses_flex_guards',
  'same key should be allowed in another tenant',
  'DuplicateFieldKey',
  'get_schema',
]);

requireAll('crates/modules/flex/tests/generic_attached_storage.rs', [
  'generic_attached_values_split_shared_and_exact_locale_rows',
  'exact_locale_authoring_does_not_seed_from_read_fallback',
]);

requireAll('crates/modules/flex/tests/postgres_generic_attached_storage.rs', [
  'postgres_generic_category_donor_roundtrips_and_advances_definition_generation',
  'RUSTOK_FLEX_TEST_POSTGRES_URL',
  'generation(&db).await > generation_before',
  'generic values must remain tenant-isolated',
]);

requireAll('crates/modules/rustok-taxonomy/tests/owner_identity.rs', [
  'owner_identity_is_bounded_by_tenant_and_term_kind',
  'TaxonomyModule.migrations()',
  'TaxonomyService::new',
  'TaxonomyTermKind::Category',
  'TaxonomyTermKind::Category, tag_id',
]);

requireAll('.github/workflows/taxonomy-category-flex-donor-contract.yml', [
  'TARGET_SHA: ${{ github.event.pull_request.head.sha || github.sha }}',
  'ref: ${{ env.TARGET_SHA }}',
  'Assert exact checked-out SHA',
  'Check CAT-4 Rust formatting only',
  'crates/modules/flex/src/graphql/runtime.rs',
  'crates/modules/rustok-taxonomy/src/category_delete.rs',
  'apps/server/src/graphql/schema.rs',
  'taxonomy_category_flex_attached_postgres',
  'generic_attached_definitions',
  'generic_attached_storage',
  'postgres_generic_attached_storage',
  'RUSTOK_FLEX_TEST_POSTGRES_URL',
]);

for (const forbidden of [
  'TaxonomyCategoryFieldDefinitionService',
  'taxonomy_category_field_definitions',
  'taxonomy_category_custom_field_engine',
]) {
  for (const file of rustFiles('crates/modules/rustok-taxonomy/src')) {
    if (read(file).includes(forbidden)) {
      throw new Error(`CAT-4 must reuse Flex rather than introduce ${forbidden} in ${file}`);
    }
  }
}

console.log('Taxonomy Category Flex donor source contract: OK');
