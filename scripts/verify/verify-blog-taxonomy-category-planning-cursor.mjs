#!/usr/bin/env node

import fs from 'node:fs';

const failures = [];
const read = (path) => fs.readFileSync(path, 'utf8');
const requireFile = (path) => {
  if (!fs.existsSync(path)) failures.push(`${path}: file is required`);
};
const requireAbsent = (path) => {
  if (fs.existsSync(path)) failures.push(`${path}: retired file must remain absent`);
};
const requireMarker = (source, marker, label = marker) => {
  if (!source.includes(marker)) failures.push(`missing ${label}`);
};
const rejectMarker = (source, marker, label = marker) => {
  if (source.includes(marker)) failures.push(`must not contain ${label}`);
};

const currentCursorPath = 'crates/modules/rustok-blog/docs/implementation-plan.md';
const categoryPath = 'crates/modules/rustok-blog/docs/category-hierarchy-contract.md';
const docsReadmePath = 'crates/modules/rustok-blog/docs/README.md';
const entitiesPath = 'crates/modules/rustok-blog/src/entities/mod.rs';

for (const path of [
  currentCursorPath,
  categoryPath,
  docsReadmePath,
  entitiesPath,
  'crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema.rs',
  'crates/modules/rustok-blog/tests/category_taxonomy_translation_provider_retirement.rs',
]) {
  requireFile(path);
}

for (const path of [
  'crates/modules/rustok-blog/src/translation_target.rs',
  'crates/modules/rustok-blog/src/translation_target_tests.rs',
  'crates/modules/rustok-blog/src/translation_evidence.rs',
  'crates/modules/rustok-blog/src/entities/translation_change.rs',
  'crates/modules/rustok-blog/tests/category_translation_target_postgres_test.rs',
  'crates/modules/rustok-blog/contracts/evidence/blog-category-translation-postgres-source.json',
  'scripts/verify/verify-blog-category-translation-postgres-source.mjs',
]) {
  requireAbsent(path);
}

if (failures.length === 0) {
  const entities = read(entitiesPath);
  requireMarker(read(currentCursorPath), '(README.md)', 'link to the current developer guide');
  requireMarker(read(docsReadmePath), '(category-hierarchy-contract.md)', 'link to Category ownership');
  requireMarker(read(categoryPath), 'taxonomy_category_hierarchy', 'canonical hierarchy storage');

  rejectMarker(entities, 'blog_category_translation', 'retired donor entity exposure');
  rejectMarker(entities, 'translation_change', 'retired change entity registration');
}

if (failures.length > 0) {
  console.error('[blog-taxonomy-category-planning-cursor] verification failed');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log(
  '[blog-taxonomy-category-planning-cursor] live guide and retired Category source boundary verified',
);
