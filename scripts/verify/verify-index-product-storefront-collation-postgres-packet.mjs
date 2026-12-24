#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-product-storefront-collation-postgres-packet] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

const ownerPath = 'crates/modules/rustok-product/src/services/catalog/queries.rs';
const owner = requireMarkers(ownerPath, [
  'fn product_title_search_condition(',
  'let pattern = product_title_substring_like_pattern(search);',
  "LOWER(pt.title) LIKE LOWER($2) ESCAPE '!'",
]);
const titleSearch = owner.slice(owner.indexOf('fn product_title_search_condition('));
if (titleSearch.includes('COLLATE')) {
  fail(`${ownerPath} must remain the owner/default-collation side of the retained evidence packet`);
}

const localizedCompilerPath = 'crates/modules/rustok-index/src/application/postgres_localized_query.rs';
const localizedCompiler = requireMarkers(localizedCompilerPath, [
  'FilterExpr::TextLike(path, pattern) => {',
  'COLLATE \\"C\\"',
]);
const likeStart = localizedCompiler.indexOf('FilterExpr::TextLike(path, pattern) => {');
const likeEnd = localizedCompiler.indexOf('\n        }', likeStart);
const like = localizedCompiler.slice(likeStart, likeEnd);
if (
  likeEnd <= likeStart || !like.includes('field_sql_for_path(plan, path, alias)?') ||
  !like.includes('bindings.push(PostgresBindValue::Text(pattern.clone()))') ||
  !like.includes("{} LIKE {pattern} ESCAPE E'") || !like.includes('sql.scalar')
) {
  fail(`${localizedCompilerPath} must compile escaped PostgreSQL LIKE over the shared scalar expression with a bound pattern`);
}

const packetPath = 'crates/modules/rustok-distribution/tests/product_storefront_search_collation_postgres.rs';
const packet = requireMarkers(packetPath, [
  'RUSTOK_PRODUCT_STOREFRONT_COLLATION_DATABASE_URL',
  'rustok_product::migrations::migrations()',
  'IndexModule.migrations()',
  'generic_like_default_vs_index_c_collation_matrix',
  'translation.title LIKE $2',
  '(translation.title COLLATE "C") LIKE $2',
  "ESCAPE E'\\\\'",
  'd.datlocprovider::text AS provider',
  'd.datcollate AS lc_collate',
  'd.datctype AS lc_ctype',
  "to_jsonb(d)->>'daticulocale'",
  'pg_database_collation_actual_version(d.oid)',
  'if stored != actual',
  'owner istanbul ASCII-upper=',
  'default_like_ids != index_c_ids',
  'Generic title LIKE collation mismatch',
  'literal_owner_title_ids(db, search)',
  "LOWER(translation.title) LIKE LOWER($2) ESCAPE '!'",
  'assert_ne!(',
  'owner_ids, generic_ids,',
  'ASCII case-sensitive upper',
  'ASCII case-sensitive lower',
  'Unicode NFC remains byte-distinct',
  'Unicode NFD remains byte-distinct',
  'underscore wildcard',
  'escaped underscore literal',
  'percent wildcard',
  'escaped percent literal',
  'sharp-s remains distinct from ASCII SS',
  'ASCII SS remains distinct from sharp-s',
  'search: r"A\\_B"',
  'search: r"100\\%"',
]);

for (const forbidden of [
  'CREATE COLLATION',
  'env::var("DATABASE_URL")',
  'ALTER TABLE product_translations',
  'SET lc_collate',
  'lower(translation.title)',
  'ILIKE',
]) {
  if (packet.includes(forbidden)) {
    fail(`${packetPath} must observe deployment/default collation rather than manufacture parity: ${forbidden}`);
  }
}

requireMarkers('crates/modules/rustok-product/ports/src/catalog_query_input.rs', [
  'pub const MAX_STOREFRONT_PRODUCT_SEARCH_BYTES: usize = 1022;',
]);
requireMarkers('crates/modules/rustok-index/src/application/postgres_value_sql.rs', [
  'IndexValueType::String => format!',
  'COLLATE \\"C\\"',
]);
requireMarkers('crates/modules/rustok-index/src/application/validation.rs', [
  'const MAX_TEXT_LIKE_PATTERN_BYTES: usize = 1024;',
]);

console.log('[verify-index-product-storefront-collation-postgres-packet] retained collation packet distinguishes literal Product search from generic Index LIKE; PostgreSQL execution/admission remains maintainer-owned');
