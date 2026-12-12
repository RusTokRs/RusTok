#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-localized-query-postgres-fold] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

const compilerPath = 'crates/modules/rustok-index/src/application/postgres_localized_query.rs';
requireMarkers(compilerPath, [
  'pub struct CompiledPostgresLocalizedPageQuery',
  'pub struct LocalizedQueryPlanFingerprint',
  'pub fn compile_postgres_localized_page_query(',
  'const ROOT_ALIAS: &str = "t0";',
  'const REQUESTED_ALIAS: &str = "t1";',
  'const FALLBACK_ALIAS: &str = "t2";',
  'const ANY_LOCALE_ALIAS: &str = "t3";',
  'const EARLIER_ANCHOR_ALIAS: &str = "t4";',
  'LEFT JOIN index_entities AS {requested}',
  '{requested}.schema_fingerprint = {root}.schema_fingerprint',
  'LEFT JOIN index_entities AS {fallback_alias}',
  '{fallback_alias}.schema_fingerprint = {root}.schema_fingerprint',
  'NOT EXISTS (SELECT 1 FROM index_entities AS {earlier}',
  "{earlier}.locale_key <> ''",
  '{earlier}.locale_key COLLATE',
  '{earlier}.schema_fingerprint = {root}.schema_fingerprint',
  'EXISTS (SELECT 1 FROM index_entities AS {any_alias}',
  "{any_alias}.locale_key <> ''",
  '{any_alias}.schema_fingerprint = {root_alias}.schema_fingerprint',
  "{scope} AND {root}.locale_key <> ''",
  'CASE WHEN {requested}.entity_id IS NOT NULL THEN {requested_raw}',
  'WHEN {fallback}.entity_id IS NOT NULL THEN {fallback_raw}',
  'localized_plan_fingerprint(query, ordinary_plan_fingerprint)',
  'LocalizedProjectionFallback::Null => "localized_entity_fold_plan_v1"',
  '"localized_entity_fold_plan_first_admitted_locale"',
  'last_resort_projection_changes_no_bind_count_or_page_selection',
  'anchor_only_page_omits_projection_locale_joins',
  'b"rustok-index-localized-plan-v1"',
  'compile_pagination_with_lookahead',
  'compile_filter(plan, filter, &mut bindings)?',
  'compile_order_keys(plan, &mut base.from_sql, &mut bindings)?',
  'compile_many_projections(plan, &mut select, &mut bindings)?',
  'let mut terms = order_terms(plan, order_keys);',
  'COUNT(*)::bigint AS',
  '__exact_count',
  'compiled_mut(&mut self) -> &mut CompiledPostgresQuery',
]);
requireMarkers('crates/modules/rustok-index/src/application/postgres_localized_query_result.rs', [
  'pub enum PostgresLocalizedQueryDecodeError',
  'pub fn decode_postgres_localized_query_page(',
  'LocalizedPlanFingerprintMismatch',
  'compiled.columns != expected_columns',
  'compiled.many_relations != expected_many_relations(&plan)',
  'decode_nested_relations(compiled, row)?',
  'localized_absence_allowed: bool',
  'field.nullable || localized_absence_allowed',
  'LocalizedIndexCursor {',
  'LocalizedCursorCodec::encode_for_query(',
  '&cursor, query, self',
  'IndexQueryPage {',
]);
requireMarkers('crates/modules/rustok-index/src/application/localized_validation.rs', [
  'LinkedPathPending(FieldPath)',
  'LocalizedProjectionMany(FieldPath)',
  'LocalizedProjectionInOrdinaryFilter(FieldPath)',
  'LocalizedProjectionInOrder(FieldPath)',
]);
requireMarkers('crates/modules/rustok-index/src/application/mod.rs', [
  'mod postgres_localized_query;',
  'mod postgres_localized_query_result;',
  'CompiledPostgresLocalizedPageQuery, LocalizedQueryPlanFingerprint,',
  'PostgresLocalizedQueryBuildError,',
  'pub use postgres_localized_query_result::PostgresLocalizedQueryDecodeError;',
]);

requireMarkers('crates/modules/rustok-index/src/infrastructure/postgres/postgres_reference_equivalence_tests/hardening.rs', [
  'postgres_localized_scope_matches_only_on_the_admitted_anchor',
  'postgres_localized_nested_scope_respects_anchor_and_target_admission',
]);

const ordinaryCompiler = read('crates/modules/rustok-index/src/application/postgres_query_sql.rs');
if (ordinaryCompiler.includes('localized_entity_fold_plan_v1')) {
  fail('ordinary exact-locale SQL compiler must not absorb localized fold semantics');
}

console.log('[verify-index-localized-query-postgres-fold] localized root identity fold page/count compiler and decoder remain source-locked');
