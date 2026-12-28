#!/usr/bin/env node

import fs from 'node:fs';

const read = (file) => fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : '';
const failures = [];
const requireMarker = (file, marker, label = marker) => {
  const source = read(file);
  if (!source.includes(marker)) failures.push(`${file}: missing ${label}`);
};
const rejectMarker = (file, marker, label = marker) => {
  const source = read(file);
  if (source.includes(marker)) failures.push(`${file}: must not contain ${label}`);
};

const migration = 'crates/modules/rustok-forum/src/migrations/m20260823_000029_add_forum_taxonomy_category_binding.rs';
const migrationRegistry = 'crates/modules/rustok-forum/src/migrations/mod.rs';
const backfillContracts = 'docs/migrations/backfill-contracts.json';
const relation = 'crates/modules/rustok-forum/src/entities/forum_category_taxonomy_binding.rs';
const runtimeTest = 'crates/modules/rustok-forum/tests/category_taxonomy_binding.rs';
const entities = 'crates/modules/rustok-forum/src/entities/mod.rs';
const legacyCategory = 'crates/modules/rustok-forum/src/entities/forum_category.rs';
const categoryService = 'crates/modules/rustok-forum/src/services/category.rs';
const categoryOwner = 'crates/modules/rustok-forum/src/services/category_owner.rs';
const categoryCommandOwner = 'crates/modules/rustok-forum/src/services/category_command.rs';
const categoryTaxonomySync = 'crates/modules/rustok-forum/src/services/category_taxonomy_sync.rs';
const categoryTaxonomyPort = 'crates/modules/rustok-forum/src/ports/taxonomy.rs';
const nativeTaxonomyPort = 'crates/modules/rustok-distribution/src/forum_taxonomy_port.rs';
const nativeRuntimeTest = 'crates/modules/rustok-distribution/tests/forum_moderation_lost_response_postgres.rs';
const retiredCategoryServices = [
  'crates/modules/rustok-forum/src/services/category_mutation_support.rs',
  'crates/modules/rustok-forum/src/services/category_import.rs',
  'crates/modules/rustok-forum/src/services/category_projection_owner.rs',
  'crates/modules/rustok-forum/src/services/category_command_owner.rs',
];
const categoryPresentationLegacy = 'crates/modules/rustok-forum/src/category_presentation.rs';
const categoryLifecycle = 'crates/modules/rustok-forum/src/services/category_lifecycle.rs';
const forumServices = 'crates/modules/rustok-forum/src/services/mod.rs';
const forumLib = 'crates/modules/rustok-forum/src/lib.rs';
const forumModule = 'crates/modules/rustok-forum/src/module.rs';
const forumManifest = 'crates/modules/rustok-forum/rustok-module.toml';
const forumComposition = 'modules.toml';
const taxonomyHierarchy = 'crates/modules/rustok-taxonomy/src/owner_category_hierarchy_mutation.rs';
const taxonomyRead = 'crates/modules/rustok-taxonomy/src/owner_category_read.rs';
const taxonomyLib = 'crates/modules/rustok-taxonomy/src/lib.rs';

for (const file of [
  migration, migrationRegistry, backfillContracts, entities,
  legacyCategory, categoryService, categoryOwner, categoryTaxonomySync,
  categoryTaxonomyPort, nativeTaxonomyPort, nativeRuntimeTest,
  categoryCommandOwner, categoryLifecycle, forumServices,
  forumLib, forumModule, forumManifest, forumComposition, taxonomyHierarchy, taxonomyRead, taxonomyLib,
]) {
  if (!fs.existsSync(file)) failures.push(`${file}: file is required`);
}

if (failures.length === 0) {
  requireMarker(migration, 'forum_category_taxonomy_bindings', 'typed Forum→Taxonomy binding table');
  requireMarker(migration, 'fk_forum_category_taxonomy_binding_forum', 'Forum composite foreign key');
  requireMarker(migration, 'fk_forum_category_taxonomy_binding_taxonomy', 'Taxonomy composite foreign key');
  requireMarker(migrationRegistry, 'm20260823_000029_add_forum_taxonomy_category_binding', 'CAT-5 migration registration');
  requireMarker(backfillContracts, 'forum-taxonomy-category-binding-bootstrap', 'CAT-5 backfill declaration');
  // The forum-side binding entity and its staged runtime test were retired once the Taxonomy owner
  // took over category identity: the binding table is now reached only from the published backfill
  // migration (`mod migration_forum_category_taxonomy_binding` inside m20260823_000030), and no
  // `ForumCategoryTaxonomyBindingService` exists anywhere in the tree. Both paths therefore have to
  // stay removed instead of being recreated to satisfy a mid-cutover pin.
  for (const retired of [relation, runtimeTest]) {
    if (fs.existsSync(retired)) {
      failures.push(`${retired}: retired Forum binding seam file must stay removed`);
    }
  }
  rejectMarker(
    entities,
    'forum_category_taxonomy_binding;',
    'retired Forum binding entity re-export',
  );
  rejectMarker(legacyCategory, 'taxonomy_category_id', 'retired Taxonomy identity column in Forum Category');
  // Hierarchy storage moved to the Taxonomy owner; the cleanup migration dropped these columns.
  for (const retired of ['pub parent_id', 'pub position', 'pub icon', 'pub color']) {
    rejectMarker(legacyCategory, retired, `retired Forum Category hierarchy column ${retired}`);
  }
  requireMarker(
    migrationRegistry,
    'm20260916_000032_clean_forum_category_canonical_taxonomy',
    'registered legacy hierarchy cleanup migration',
  );

  requireMarker(categoryService, 'pub(super) struct CategoryService;', 'Forum Category persistence seam');
  requireMarker(categoryService, 'pub(crate) async fn load_categories_in_tx(', 'bounded Forum Category loader');
  requireMarker(categoryService, 'fn validate_category_name', 'Forum-local Category validation');
  requireMarker(categoryService, 'fn normalize_required_slug', 'Forum-local slug validation');
  requireMarker(categoryService, 'pub(crate) async fn insert_import_category_with_port_in_tx(', 'Forum import owner');
  requireMarker(categoryService, 'taxonomy_sync::shift_category_siblings_for_insert_in_tx(', 'Taxonomy-owned insertion shift');
  requireMarker(categoryService, 'taxonomy_sync::load_category_owner_snapshot_in_tx', 'Taxonomy owner projection');
  requireMarker(categoryService, 'taxonomy_sync::sync_category_copy_in_tx(', 'Taxonomy owner sync');
  requireMarker(categoryService, 'lock_category_hierarchy_writer_in_tx', 'canonical hierarchy lock');
  requireMarker(categoryService, '#[path = "category_taxonomy_sync.rs"]', 'canonical owner port adapter');
  requireMarker(categoryOwner, 'pub fn with_taxonomy_port', 'explicit owner port binding');
  requireMarker(categoryOwner, 'self.commands = self.commands.with_port(port.clone())', 'bound command owner');
  requireMarker(categoryOwner, 'self.lifecycle = self.lifecycle.with_port(port.clone())', 'bound lifecycle owner');
  requireMarker(forumServices, 'pub use category_owner::CategoryService;', 'canonical Category facade');

  requireMarker(categoryCommandOwner, 'taxonomy_sync::move_category_in_tx', 'Taxonomy-owned Category move');
  requireMarker(categoryCommandOwner, 'taxonomy_sync::reorder_category_siblings_in_tx', 'Taxonomy-owned Category reorder');
  requireMarker(categoryLifecycle, '.load_category_parents(txn.into(), storage.for_adapter(), category_ids)', 'Taxonomy-owned lifecycle hierarchy read');
  requireMarker(categoryLifecycle, 'validate_category_parent_projection', 'bounded lifecycle hierarchy integrity');
  for (const file of [categoryService, categoryOwner, categoryCommandOwner, categoryLifecycle, categoryTaxonomySync, categoryTaxonomyPort]) {
    rejectMarker(file, 'rustok_taxonomy::entities', 'direct Taxonomy persistence access');
    rejectMarker(file, 'rustok_taxonomy::', 'direct Taxonomy owner access instead of the Forum port');
    rejectMarker(file, 'crate::category_presentation', 'retired Forum presentation owner');
  }
  requireMarker(categoryService, '.lock_category_hierarchy_writer_in_tx(&txn, storage.for_adapter())', 'bound category hierarchy writer lock');
  for (const marker of ['port.sync_category_copy_in_tx(', 'port.shift_category_siblings_for_insert_in_tx(', 'port.move_category_in_tx(', 'port.reorder_category_siblings_in_tx(']) {
    requireMarker(categoryTaxonomySync, marker, 'transaction-bound Forum port delegation');
  }
  requireMarker(categoryTaxonomyPort, 'pub trait ForumTaxonomyPort', 'Forum-owned canonical port');
  requireMarker(nativeTaxonomyPort, 'impl ForumTaxonomyPort for NativeForumTaxonomyPort', 'native Distribution adapter');
  requireMarker(nativeTaxonomyPort, 'rustok_taxonomy::lock_category_hierarchy_writer_in_tx(txn, tenant_id)', 'canonical Taxonomy lock');
  requireMarker(nativeTaxonomyPort, 'rustok_taxonomy::sync_module_category_with_owned_aliases_in_tx(', 'canonical Taxonomy copy');
  requireMarker(nativeTaxonomyPort, 'rustok_taxonomy::shift_module_category_siblings_for_insert_in_tx(', 'canonical Taxonomy insertion');
  requireMarker(nativeTaxonomyPort, 'rustok_taxonomy::move_module_category_in_tx(', 'canonical Taxonomy move');
  requireMarker(nativeTaxonomyPort, 'rustok_taxonomy::reorder_module_category_siblings_in_tx(', 'canonical Taxonomy reorder');
  requireMarker(nativeTaxonomyPort, 'TaxonomyOwnerCategoryReader::load_module_category_parents_in_strict', 'canonical Taxonomy lifecycle reads');
  requireMarker(nativeTaxonomyPort, 'TaxonomyOwnerCategoryReader::load_scoped_categories_in_strict', 'canonical scoped owner projection');
  requireMarker(nativeTaxonomyPort, 'module_scope: FORUM_MODULE_SLUG.to_owned()', 'Forum module scoped Taxonomy identity');
  rejectMarker(nativeTaxonomyPort, 'rustok_taxonomy::entities', 'direct Taxonomy persistence access');
  requireMarker(nativeRuntimeTest, 'postgres_native_forum_category_binding_uses_taxonomy_placement', 'current real PostgreSQL owner proof');
  for (const marker of [
    'in_process_forum_taxonomy_port(peer.clone())',
    'ReorderCategorySiblingsInput',
    'MoveCategoryInput',
    'get_with_locale_fallback',
    'taxonomy_category_hierarchy WHERE tenant_id = $1 AND term_id = $2',
  ]) {
    requireMarker(nativeRuntimeTest, marker, 'actual native Category placement and independent read evidence');
  }
  rejectMarker(forumServices, 'include!("category_command.rs")', 'retired direct-persistence command include');

  for (const retired of [...retiredCategoryServices, categoryPresentationLegacy]) {
    if (fs.existsSync(retired)) failures.push(`${retired}: retired direct-persistence helper must stay absent`);
  }

  requireMarker(forumLib, 'pub use module::ForumModule;', 'canonical Forum module registration');
  requireMarker(forumModule, '&["content", "events", "media", "taxonomy"]', 'Forum runtime dependency set');
  for (const dependency of ['content', 'events', 'media', 'taxonomy']) {
    requireMarker(forumManifest, `${dependency} = { version_req = ">=0.1.0" }`, 'Forum manifest dependency');
  }
  requireMarker(forumComposition, 'forum = { crate = "rustok-forum", source = "path", path = "crates/modules/rustok-forum", depends_on = ["content", "events", "media", "taxonomy"] }', 'Forum composition dependency set');
  rejectMarker(forumManifest, 'tenant = { version_req = ">=0.1.0" }', 'stale Forum tenant runtime dependency');
  rejectMarker(forumComposition, 'depends_on = ["content", "media", "taxonomy", "tenant"]', 'stale Forum tenant composition dependency');

  requireMarker(taxonomyHierarchy, 'pub async fn move_module_category_in_tx', 'Taxonomy Category move owner');
  requireMarker(taxonomyHierarchy, 'pub async fn shift_module_category_siblings_for_insert_in_tx', 'Taxonomy Category insertion owner');
  requireMarker(taxonomyRead, 'pub async fn load_module_category_sibling_ids_in', 'Taxonomy Category sibling read owner');
  requireMarker(taxonomyLib, 'move_module_category_in_tx', 'exported Taxonomy Category move owner');
  requireMarker(taxonomyLib, 'shift_module_category_siblings_for_insert_in_tx', 'exported Taxonomy Category insertion owner');
}

if (failures.length > 0) {
  console.error('[forum-taxonomy-category-binding] boundary verification failed');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log('[forum-taxonomy-category-binding] historical binding and current native Taxonomy owner boundary verified');
