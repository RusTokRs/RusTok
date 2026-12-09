#!/usr/bin/env node
// Source-only hierarchy ownership; no database/closure compatibility evidence.
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = process.env.RUSTOK_VERIFY_REPO_ROOT ?? path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (file) => readFileSync(path.join(root, file), 'utf8');
const forms = read('crates/modules/rustok-product/src/services/catalog_schema_service/effective_forms.rs');
const owner = read('crates/modules/rustok-taxonomy/src/owner_category_read.rs');
const errors = [];

function need(source, marker, boundary) {
  if (!source.includes(marker)) errors.push(`${boundary}: missing ${marker}`);
}

function section(source, start, end) {
  const offset = source.indexOf(start);
  const limit = source.indexOf(end, offset + start.length);
  if (offset >= 0 && limit > offset) return source.slice(offset, limit);
  errors.push(`Missing ordered source boundaries: ${start}, ${end}`);
  return '';
}

for (const marker of ['pub async fn load_scoped_categories_in<C>(', 'Self::load_scoped_categories_in(', 'C: ConnectionTrait']) {
  need(owner, marker, 'Taxonomy owner reader');
}

const labels = section(forms, 'let product_category_ids = load_product_category_ids', 'let category_rank');
for (const marker of [
  'load_product_category_ids(&self.db, tenant_id).await?',
  'load_taxonomy_category_parent_map( &self.db, taxonomy_port.as_ref(), tenant_id, &product_category_ids,',
  'taxonomy_ancestor_chain(category_id, &parent_map)?',
]) need(labels.replace(/\s+/g, ' '), marker, 'Product group labels');

const schemas = section(forms, 'async fn load_category_schema_map<C>(', 'let local_rows');
need(schemas.replace(/\s+/g, ' '),
  'load_taxonomy_category_parent_map( db, taxonomy_port, tenant_id, &category_ids,',
  'Product schema map');

const projection = section(forms, 'pub(crate) async fn load_taxonomy_category_parent_map<C>(', 'fn taxonomy_ancestor_chain(');
for (const marker of [
  'requested_ids.chunks(TAXONOMY_CATEGORY_READ_BATCH_SIZE)',
  '.load_scoped_categories(',
  'connection.as_taxonomy_connection(),',
  'taxonomy_category_parent_map(&requested_ids, owners)',
  'owner.canonical_key != format!("product-category-{}", owner.id)',
  'owner.scope_value.as_deref() != Some("product")',
  'parent_map.insert(owner.id, owner.parent_id).is_some()',
  'parent_map.len() != expected_ids.len()',
  '!parent_map.contains_key(parent_id)',
  '!visiting.insert(category_id)',
  'super::taxonomy_projection_error(',
]) need(projection, marker, 'Canonical Taxonomy parent projection');

for (const marker of [
  'seen.insert(current_id)',
  'category_taxonomy_hierarchy_builds_root_to_leaf_ancestor_chain',
  'category_taxonomy_hierarchy_fails_closed_on_missing_or_cyclic_owner_state',
  'taxonomy_category_parent_projection_rejects_missing_extra_and_duplicate_owners',
  'taxonomy_category_parent_projection_rejects_invalid_owner_contract',
  'taxonomy_category_parent_projection_rejects_missing_parents_and_cycles',
]) need(forms, marker, 'Product ancestry');

for (const retired of ['catalog_category_closure', 'product_catalog_category_taxonomy_bindings', 'ProductCategoryPathRow', 'path_to_id']) {
  if (forms.includes(retired)) errors.push(`Retired hierarchy source: ${retired}`);
}
if (projection.includes('CommerceError::Validation')) {
  errors.push('Persisted projection failures must be internal, not client validation');
}
if (errors.length) throw Error(errors.join('\n'));
console.log('Product schema ancestry: bounded Taxonomy owner reads and exact parent projection source-locked');
