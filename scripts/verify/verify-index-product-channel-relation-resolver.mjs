#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-product-channel-relation-resolver] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

const visibilityPath = 'crates/modules/rustok-product/ports/src/channel_visibility.rs';
requireMarkers(visibilityPath, [
  'MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUGS: usize = 1024',
  'MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUG_BYTES: usize = 100',
  'pub fn freshness_key(&self) -> String',
  'decode_product_visibility(',
]);

const resolverPath =
  'crates/modules/rustok-product/src/services/index_channel_relation_resolver.rs';
requireMarkers('crates/modules/rustok-channel/ports/src/postgres_projection.rs', [
  'channel_index_identity_generations',
]);
requireMarkers('crates/modules/rustok-channel/src/index_identity.rs', [
  'SELECT id FROM channels WHERE tenant_id = $1 ORDER BY id LIMIT $2',
  'rustok_channel_canonical_index_slug(slug) COLLATE \\"C\\" = ANY($2::text[])',
  'channel_ids',
  'has_unversioned_identity',
]);
const resolver = requireMarkers(resolverPath, [
  'MAX_PRODUCT_SALES_CHANNEL_RELATION_RESOLVE_PAGE: usize = 64',
  'MAX_PRODUCT_SALES_CHANNEL_STABILIZATION_ATTEMPTS: usize = 3',
  'pub struct ProductSalesChannelRelationResolver',
  'pub async fn reconcile_product(',
  'pub async fn reconcile_tenant_page(',
  'ProductSalesChannelIndexRelationStore::new',
  '.commit_observation(tenant_id, product_id, &observed)',
  'channel_identity_generation: snapshot.generation',
  'ProductChannelVisibility::Unrestricted',
  'self.observer.observe(tenant_id, product_id).await? == observed',
  'ProductSalesChannelIndexRelationError::ObservationStale',
  'ProductSalesChannelRelationResolverError::TooManyResolvedChannels',
  'ProductSalesChannelRelationResolverError::ConcurrentChange',
  'ProductSalesChannelRelationResolverError::ProductNotFound',
]);
requireMarkers('crates/modules/rustok-distribution/src/product_index/channel_relation_resolver.rs', [
  'IsolationLevel::RepeatableRead',
  'AccessMode::ReadOnly',
  'ChannelIndexIdentityTransactionReadPort',
  '.read_index_identity_in(',
  '.with_claim(CHANNEL_INDEX_IDENTITY_READ_CLAIM)',
  'bind_channel_observation(',
]);
for (const forbidden of [
  'IndexMutation',
  'index_entities',
  'index_links',
  'tokio::spawn',
  'loop {',
  'sys_events',
  'TransactionalEventBus',
  'OutboxRelay',
]) {
  if (resolver.includes(forbidden)) {
    fail(`${resolverPath} contains forbidden Index/event/runtime coupling: ${forbidden}`);
  }
}

for (const ownerPath of [
  'crates/modules/rustok-product/src/services/index_channel_relation.rs',
  'crates/modules/rustok-product/src/services/index_channel_relation_freshness.rs',
  'crates/modules/rustok-product/src/services/index_channel_relation_convergence.rs',
]) {
  const owner = read(ownerPath);
  for (const forbidden of ['rustok_channel', 'rustok_index', 'FROM channels', 'JOIN channels']) {
    if (owner.includes(forbidden)) {
      fail(`${ownerPath} must remain Channel/Index independent: ${forbidden}`);
    }
  }
}

requireMarkers('crates/modules/rustok-distribution/src/product_index/mod.rs', [
  'pub(crate) mod channel_relation_resolver;',
  'mod channel_relation_convergence;',
  'mod query_admission;',
]);

const resolverDoc = requireMarkers('crates/modules/rustok-index/docs/m7-product-sales-channel-resolver.md', [
  'Status: `automatic_convergence_and_query_fence_source_complete_runtime_evidence_pending`',
  '`REPEATABLE READ`, `READ ONLY`',
  '1024 visibility slugs',
  '64 Products per',
  'three stabilization attempts',
  '`channels.is_active` is not relation identity state',
  'ProductSalesChannelIndexRelationStore::commit_observation',
  'Automatic convergence composition',
  'Product-to-SalesChannel automatic convergence',
  'Automatic convergence now re-establishes stale/missing relation freshness',
  'materialized/query freshness fence separately closes',
  'first retained PostgreSQL packet',
  'No tests, Node verifiers, Cargo checks',
]);
for (const legacy of ['Product v1', 'Product v2', 'Product v3', 'new Product Index schema version']) {
  if (resolverDoc.includes(legacy)) fail(`resolver doc retains legacy compatibility text: ${legacy}`);
}

requireMarkers('crates/modules/rustok-index/docs/m7-product-sales-channel-relation-admission.md', [
  'current Product Index graph contains the Product-to-SalesChannel link',
  'Product-owned freshness witness',
  'Channel identity generation',
  'Automatic convergence',
  'Materialized/query freshness admission',
]);
requireMarkers('crates/modules/rustok-index/docs/implementation-plan.md', [
  'bounded cross-owner Product visibility to SalesChannel UUID resolver',
  'one canonical Product Index source',
  'Freshness watermark source complete',
  'Automatic owner-change relation convergence source complete',
  'Materialized/query freshness fence source complete',
]);

const aggregate = read('scripts/verify/verify-index-query-contract.mjs');
if (!aggregate.includes("'verify-index-product-channel-relation-resolver.mjs'")) {
  fail('Index aggregate verifier does not include the Product-SalesChannel resolver guard');
}

console.log('[verify-index-product-channel-relation-resolver] resolver, freshness, convergence, and query fence composition verified');
