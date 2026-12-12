#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-localized-query-runtime] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

requireMarkers('crates/modules/rustok-index/src/application/query_port.rs', [
  'LocalizedBuild(#[from] PostgresLocalizedQueryBuildError)',
  'LocalizedDecode(#[from] PostgresLocalizedQueryDecodeError)',
  'async fn execute_localized_query(',
  'query: LocalizedEntityQuery',
  'localized Index query execution is unavailable for this adapter',
]);
requireMarkers('crates/modules/rustok-index/src/application/query_runtime.rs', [
  'use crate::domain::{IndexQuery, LocalizedEntityQuery};',
  'async fn execute_localized_query(',
  'self.port.execute_localized_query(query).await',
  '.execute_localized_query_before(query, deadline)',
]);

const postgres = requireMarkers('crates/modules/rustok-index/src/infrastructure/postgres/query_port.rs', [
  'CompiledPostgresLocalizedPageQuery',
  'domain::{IndexQuery, IndexSchema, LocalizedEntityQuery, SchemaRef}',
  'fn admitted_localized_page_query(',
  'self.apply_admissions(&query.query, page_query.compiled_mut())?;',
  'fn apply_admissions(',
  '.apply_query_admissions(query, compiled, &self.registry)',
  'async fn configure_snapshot_and_verify(',
  'READ_ONLY_SNAPSHOT_SQL',
  'verify_persisted_schemas(transaction, tenant_id, required_schemas, None).await',
  'async fn execute_localized_in_transaction(',
  'self.run_localized_query(query, Some(deadline)).await',
  'cap_statement_timeout(transaction, remaining, stage)',
  'LEAST(COALESCE(NULLIF(setting::bigint, 0), $1::bigint), $1::bigint)',
  'if remaining_ms == 0',
  'let page_rows = execute_page_rows(transaction, compiled, page_size).await?;',
  'execute_exact_count(transaction, count).await?',
  '.decode_postgres_localized_query_page(query, page_query, page_rows, exact_count_row)',
  'async fn execute_localized_query(',
  'wait_before(deadline, "prepare localized query", async {',
  'let required_schemas = required_schema_contracts(&self.registry, &query.query)?;',
  '.compile_postgres_localized_page_query(&query)?;',
  'let page_query = self.admitted_localized_page_query(&query, page_query)?;',
  'begin localized query snapshot',
  'execute_storage_before(Some(deadline), stage, self.db.begin())',
  'execute_storage_before(Some(deadline), STAGE, transaction.commit())',
  'tokio::time::timeout_at(deadline, operation)',
  'Self::finish_transaction(transaction, result, deadline).await',
]);
if (!/wait_before\(\s*deadline,\s*"page",\s*execute_page_rows\(transaction, compiled, page_size\),?\s*\)/.test(postgres)) {
  fail('localized page reads must honor the request deadline');
}
for (const [cap, phase] of [['PAGE', 'page'], ['COUNT', 'exact count']]) {
  const deadlineCall = new RegExp(`set_remaining_statement_timeout\\(\\s*transaction,\\s*deadline,\\s*${cap}_STATEMENT_TIMEOUT_MS,\\s*"${phase}",?\\s*\\)`);
  if (!deadlineCall.test(postgres)) fail(`localized ${phase} must honor the request deadline`);
}
if (!/Self::configure_snapshot_and_verify\(\s*transaction,\s*query\.query\.scope\.tenant_id,\s*required_schemas,?\s*\)\s*\.await\?;/.test(postgres)) {
  fail('localized queries must verify persisted schemas in the request tenant snapshot');
}
const preparePosition = postgres.indexOf('wait_before(deadline, "prepare localized query", async {');
const admissionPosition = postgres.indexOf('let page_query = self.admitted_localized_page_query(&query, page_query)?;');
const beginPosition = postgres.indexOf('begin localized query snapshot');
if (preparePosition < 0 || admissionPosition <= preparePosition || beginPosition <= admissionPosition) {
  fail('localized owner admission must honor the preparation deadline before storage begins');
}

requireMarkers('crates/modules/rustok-index/docs/m7-product-storefront-localized-query-architecture.md', [
  'Status: `runtime_text_pattern_identity_order_source_complete_adapter_and_evidence_pending`',
  '`execute_localized_query`',
  '`REPEATABLE READ, READ ONLY`',
  '`PostgresQueryEntityAdmission`',
  '`identity_order_direction`',
]);

console.log('[verify-index-localized-query-runtime] localized fold runtime remains source-locked behind readiness/admission/snapshot semantics with explicit identity ordering');
