#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');
const failures = [];
const normalizeWs = (str) => str.replace(/\s*\.\s*/g, '.').replace(/\s+/g, ' ');
const requireText = (source, value, label) => {
  if (!normalizeWs(source).includes(normalizeWs(value))) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (normalizeWs(source).includes(normalizeWs(value))) failures.push(`${label}: forbidden ${value}`);
};

const applications = read('crates/modules/rustok-seo/src/services/applications.rs');
const bulkModule = read('crates/modules/rustok-seo/src/services/bulk.rs');
const sitemapStart = bulkModule.indexOf('use super::sitemaps::{');
const indexRepairStart = bulkModule.indexOf('mod index_repair_background_impl {');
if (sitemapStart < 0 || indexRepairStart <= sitemapStart) {
  failures.push('sitemap worker implementation section is missing');
}
const worker = bulkModule.slice(sitemapStart, indexRepairStart);
const graphql = read('crates/modules/rustok-seo/src/graphql/mod.rs');

requireText(
  applications,
  'self.runtime.queue_sitemap_generation_background(tenant).await',
  'request-path enqueue routing',
);
requireText(
  applications,
  'pub async fn execute_next_sitemap_job(',
  'worker application boundary',
);
requireText(
  applications,
  '_authorization: &SeoWorkerAuthorization',
  'worker authorization grant',
);
requireText(
  applications,
  'self.runtime.execute_next_sitemap_job_background().await',
  'worker runtime routing',
);
for (const [value, label] of [
  ['const SITEMAP_JOB_QUEUED: &str = "queued";', 'queued phase'],
  ['const SITEMAP_JOB_RUNNING: &str = "running";', 'generation phase'],
  ['const SITEMAP_JOB_SUBMITTING: &str = "submitting";', 'submission phase'],
  ['pub(super) async fn queue_sitemap_generation_background(', 'queue implementation'],
  ['pub(super) async fn execute_next_sitemap_job_background(', 'worker implementation'],
  ['async fn execute_sitemap_generation_phase(', 'generation worker phase'],
  ['async fn execute_sitemap_submission_phase(', 'submission worker phase'],
  ['async fn persist_background_sitemap_generation(', 'transactional generation persistence'],
  ['async fn record_background_sitemap_submission(', 'transactional submission persistence'],
  ['SeoSitemapGenerated', 'generated event'],
  ['SeoSitemapSubmitted', 'submitted event'],
  ['SITEMAP_JOB_SUBMITTING.to_string()', 'generation-to-submission checkpoint'],
  ['SITEMAP_JOB_COMPLETED.to_string()', 'terminal completion'],
  ['SITEMAP_JOB_RUNNING,\n                SITEMAP_JOB_SUBMITTING', 'active job resume'],
  ['async fn prune_sitemap_history(', 'bounded sitemap history retention'],
  ['SEO_HISTORY_PRUNE_BATCH_SIZE', 'bounded sitemap retention batch'],
  ['active.is_some()', 'tenant-local queue deduplication'],
  ['urls.chunks(crate::services::SITEMAP_CHUNK_SIZE)', 'bounded sitemap files'],
]) {
  requireText(worker, value, label);
}

forbidText(
  applications,
  'self.runtime.generate_sitemaps(tenant).await',
  'synchronous sitemap facade routing',
);
forbidText(
  graphql,
  'execute_next_sitemap_job',
  'worker execution from GraphQL request path',
);

const service = read('crates/modules/rustok-seo/src/services/mod.rs');
const manifest = read('crates/modules/rustok-seo/Cargo.toml');
const productionManifest = manifest.split('[dev-dependencies]')[0];
for (const value of [
  'get::<JobContextFactory<DatabaseConnection>>()',
  'Background context provider is not initialized',
  '.with_job_context_port(job_context_port)',
]) requireText(service, value, 'selected Tenant host composition');
for (const value of [
  'port.restore(context)',
  'tokio::time::timeout(',
  'restored.id != tenant_id',
  'Background context provider is unavailable',
  'selected_tenant_read_rejects_absent_provider_and_foreign_identity',
  'selected_tenant_read_cannot_outwait_worker_budget',
]) requireText(bulkModule, value, 'bounded exact Tenant read');
forbidText(manifest, 'rustok-tenant', 'direct Tenant dependency');
const jobContext = read('crates/modules/rustok-tenant/src/ports.rs');
for (const marker of ['impl rustok_api::JobContextPort', 'TenantReadSelector::Id(expected)', 'include_inactive: true', 'row.id != expected']) {
  requireText(jobContext, marker, 'exact job context restoration');
}
requireText(productionManifest, 'rustok-api/server', 'explicit SEO server features');
forbidText(productionManifest, 'dep:rustok-tenant"', 'foreign Tenant runtime feature');
forbidText(productionManifest, 'rustok-tenant =', 'foreign Tenant runtime dependency');
forbidText(bulkModule, 'rustok_tenant::TenantService::new', 'foreign Tenant runtime construction');
forbidText(bulkModule, 'load_background_sitemap_tenant(', 'duplicate background Tenant read');
if ((bulkModule.match(/self\.restore_job_context\(job\.tenant_id\)/g) ?? []).length !== 10) {
  failures.push('all ten bulk/sitemap worker operations must use one selected job context reader');
}

const queueStart = worker.indexOf('pub(super) async fn queue_sitemap_generation_background(');
const workerStart = worker.indexOf('pub(super) async fn execute_next_sitemap_job_background(');
if (queueStart < 0 || workerStart < 0 || workerStart <= queueStart) {
  failures.push('unable to isolate sitemap queue implementation');
} else {
  const queueBody = worker.slice(queueStart, workerStart);
  for (const forbidden of [
    'collect_background_sitemap_urls(',
    'persist_background_sitemap_generation(',
    'submit_background_sitemap_endpoints(',
  ]) {
    forbidText(queueBody, forbidden, 'request-path sitemap work');
  }
}

if (failures.length > 0) {
  console.error('SEO sitemap background-worker verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '✔ sitemap mutations only enqueue and authorized worker invocations execute one durable generation or submission phase',
);
