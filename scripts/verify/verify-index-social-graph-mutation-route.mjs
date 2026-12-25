#!/usr/bin/env node

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relativePath) => fs.readFileSync(path.join(root, relativePath), 'utf8');

const source = read('crates/modules/rustok-social-graph/src/index_source.rs');
const moduleSource = read('crates/modules/rustok-social-graph/src/module.rs');
const moduleLib = read('crates/modules/rustok-social-graph/src/lib.rs');
const host = read('apps/server/src/services/social_graph_index_worker.rs');
const portable = read('crates/modules/rustok-index/ports/src/source_publication.rs');
const owner = read('crates/modules/rustok-index/src/module.rs');
const liveConsumer = read('crates/modules/rustok-social-graph/src/index_consumer.rs');
const sourceFactory = read('crates/modules/rustok-index/src/infrastructure/postgres/source_factory.rs');
const contract = read('crates/modules/rustok-index/docs/m5-social-graph-mutation-route.md');
const ackContract = read('crates/modules/rustok-index/docs/m5-mutation-event-ack-contract.md');

for (const marker of [
  'pub const SOCIAL_GRAPH_RELATION_INDEX_SOURCE: &str =',
  '"social_graph.relation.state_changed.v1"',
  'pub const SOCIAL_GRAPH_RELATION_INDEX_EVENT_DOMAIN: &str =',
  'pub const SOCIAL_GRAPH_RELATION_INDEX_SOURCE_FACTORY: &str =',
  '"social-graph-relation-index-source"',
  'get::<SocialGraphIndexSourceRegistrar>()',
  '(registrar.0)(',
  'IndexSourcePublication {',
  'constructor: social_graph_relation_index_source',
  'impl IndexSource for SocialGraphRelationPostgresIndexSource',
  'social_graph_relation_index_schema()',
  'fn social_graph_relation_index_source(',
  'derive_index_source_event_id(',
  'SOCIAL_GRAPH_RELATION_REPLAY_EVENT_DOMAIN',
  '.filter(relation::Column::TenantId.eq(request.tenant_id()))',
  '.order_by_asc(relation::Column::Id)',
  '.limit(fetch_limit)',
  'request.limit() + 1',
  'IndexSourcePage::new(&request, mutations, next_cursor)',
  'IndexSourceLoadBatch::new(&request, mutations)',
  'social_graph_relation_index_mutation(',
]) {
  assert.ok(source.includes(marker), `Social Graph Index source is missing ${marker}`);
}

assert.ok(
  moduleLib.includes('pub mod index_source;') &&
    moduleSource.includes('register_social_graph_index_source_contracts(extensions)') &&
    owner.includes('extensions.insert(rustok_index_ports::IndexSourcePublicationRegistrar(') &&
    portable.includes('pub struct IndexSourcePublicationRegistrar<E, C>'),
  'SocialGraphModule must publish schema, replay factory, and mutation route together',
);

const liveSourceMatch = liveConsumer.match(
  /pub const SOCIAL_GRAPH_INDEX_SOURCE: &str = "([^"]+)";/,
);
const replaySourceMatch = source.match(
  /pub const SOCIAL_GRAPH_RELATION_INDEX_SOURCE: &str =\s*"([^"]+)";/,
);
assert.ok(liveSourceMatch, 'live Social Graph Index consumer source identity is missing');
assert.ok(replaySourceMatch, 'Social Graph replay source identity is missing');
assert.equal(
  replaySourceMatch[1],
  liveSourceMatch[1],
  'live and replay paths must share one Index inbox source identity',
);
for (const marker of [
  'social_graph_relation_index_mutation(',
  'MutationDelivery::from_event(',
  'pub async fn acknowledge_consumed<F, Fut>(',
  'has_terminal_receipt(consumed.envelope())',
  'SocialGraphIndexConsumerError::MissingTerminalReceipt',
  'acknowledge(consumed.clone())',
]) {
  assert.ok(
    liveConsumer.includes(marker),
    `live Social Graph consumer is missing canonical projection/ack marker ${marker}`,
  );
}

const productionSource = source.split('#[cfg(test)]\nmod tests')[0];
assert.doesNotMatch(productionSource, /use rustok_index::|PostgresIndexSourceFactory|register_index_source\(/);
assert.match(liveConsumer, /MutationDelivery::from_event\(\s*SOCIAL_GRAPH_INDEX_SOURCE,\s*mutation,?\s*\)/);
const projectionStart = host.indexOf('match consumer.project_consumed(consumed).await');
assert.ok(projectionStart >= 0 && host.indexOf('return acknowledge_terminal_result(', projectionStart) > projectionStart);
assert.ok(host.includes('.acknowledge_consumed(consumed, move |delivery| {'));
assert.ok(host.includes('group.acknowledge(&delivery).await'));
const ackStart = liveConsumer.indexOf('pub async fn acknowledge_consumed<F, Fut>');
assert.ok(liveConsumer.indexOf('SocialGraphIndexConsumerError::MissingTerminalReceipt', ackStart)
  < liveConsumer.indexOf('acknowledge(consumed.clone())', ackStart));
for (const marker of [
  '.registering_module_slug()',
  '.register(owner.clone(), publication.schema)',
  'SelectedIndexSourceFactory {',
  '.register(',
  'extensions.insert(schemas);',
  'extensions.insert(factories);',
  'extensions.insert(routes);',
  'crate::register_index_source(',
  'selected_publication_is_atomic_and_materializes_scoped_owner',
]) assert.ok(sourceFactory.includes(marker), 'Selected Index publication missing ' + marker);
const scope = sourceFactory.indexOf('pub(crate) fn register_selected_index_source(');
const route = sourceFactory.indexOf('.map_err(|error| IndexSourcePublicationError::EventRoute(', scope);
assert.ok(scope >= 0 && route > scope && route < sourceFactory.indexOf('extensions.insert(schemas);', scope));

for (const marker of [
  'materialize_index_mutation_event_registry(&staged)',
  'SharedIndexMutationEventRegistry',
  'MutationEventRegistry(#[source] IndexMutationEventError)',
  'staged.insert(event_registry)',
  '*extensions = staged',
]) {
  assert.ok(
    sourceFactory.includes(marker),
    `PostgreSQL source composition is missing atomic event route marker ${marker}`,
  );
}

assert.ok(
  sourceFactory.indexOf('materialize_index_mutation_event_registry(&staged)') <
    sourceFactory.indexOf('*extensions = staged'),
  'event routes must validate before staged runtime extensions are committed',
);

for (const marker of [
  'source_complete_runtime_execution_pending',
  'social_graph.relation.state_changed.v1',
  'rustok-social-graph.relation-replay-v1',
  'limit + 1',
  'Atomic source and route materialization',
  'existing Social Graph Iggy worker',
]) {
  assert.ok(contract.includes(marker), `Social Graph mutation route contract is missing ${marker}`);
}

assert.ok(
  ackContract.includes('First production route: Social Graph') &&
    ackContract.includes('./m5-social-graph-mutation-route.md') &&
    ackContract.includes('Product, ProductVariant, or SalesChannel event routes'),
  'M5 acknowledgement contract must record the first route without claiming full owner coverage',
);

assert.ok(
  !source.includes('tokio::spawn') &&
    !source.includes('acknowledge(') &&
    !source.includes('index_entities') &&
    !source.includes('index_inbox'),
  'source registration must not start workers, acknowledge brokers, or write Index tables directly',
);

console.log(
  '[verify-index-social-graph-mutation-route] bounded Social Graph source and exact event route verified',
);