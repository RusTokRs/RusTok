#!/usr/bin/env node
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (name) => fs.readFileSync(path.join(root, name), 'utf8');
const requireMarkers = (text, markers) => {
  for (const marker of markers) assert.ok(text.includes(marker), 'Missing: ' + marker);
};
const portable = read('crates/modules/rustok-index/ports/src/mutation_projection.rs');
const native = read('crates/modules/rustok-index/src/infrastructure/postgres/mutation_projection.rs');
const owner = read('crates/modules/rustok-index/src/module.rs');
const consumer = read('crates/modules/rustok-social-graph/src/index_consumer.rs').split('#[cfg(test)]')[0];
const host = read('apps/server/src/services/social_graph_index_worker.rs').split('#[cfg(test)]')[0];

requireMarkers(portable, [
  'pub trait IndexMutationProjectionPort<T: Sync>',
  'pub struct IndexMutationProjectionFactory<C, T: Sync>',
  'async fn register_tenant_schema', 'async fn apply_on',
  'async fn has_terminal_delivery_on', 'async fn terminal_delivery_identities_after',
]);
assert.doesNotMatch(portable, /sea_orm|PostgresMutationStore|PostgresSchemaRegistrationStore/);
requireMarkers(owner, ['extensions.insert(rustok_index_ports::IndexMutationProjectionFactory(', 'crate::in_process_index_mutation_projection']);
requireMarkers(native, [
  'impl IndexMutationProjectionPort<DatabaseTransaction> for NativeIndexMutationProjection',
  'delivery.source_name() != self.source',
  'delivery.mutation().key().schema != self.schema.reference',
  'registry.register(schema.clone())?',
  '.apply_in_transaction(transaction, &self.registry, delivery)',
  'PostgresMutationStore::has_terminal_delivery_in_transaction(transaction, delivery)',
  '.terminal_delivery_identities_after(&self.source, after, limit)',
]);
assert.equal(native.match(/self\.require_scope\(delivery\)\?/g)?.length, 4);
assert.doesNotMatch(consumer, /PostgresMutationStore|PostgresSchemaRegistrationStore|SchemaRegistry::new|use rustok_index::/);
requireMarkers(consumer, [
  'projection: Arc<dyn IndexMutationProjectionPort<DatabaseTransaction>>',
  '(factory.0)(',
  '.register_tenant_schema(envelope.tenant_id())',
  '.apply_on(&transaction, &delivery)',
  '.has_terminal_delivery_on(&transaction, &delivery)',
  'SocialGraphIndexDlqReceiptStore::record_projection_completion(&transaction, &identity)',
]);
const live = consumer.split('pub async fn project_consumed(')[1];
assert.ok(live, 'Owner live projection must exist');
const ordered = [
  '.register_tenant_schema(envelope.tenant_id())',
  '.admit_projection(&transaction, &identity)',
  '.apply_on(&transaction, &delivery)',
  'SocialGraphIndexDlqReceiptStore::record_projection_completion(&transaction, &identity)',
  '.commit()',
];
let previous = -1;
for (const marker of ordered) {
  const next = live.indexOf(marker, previous + 1);
  assert.ok(next > previous, 'Missing or out-of-order live projection step: ' + marker);
  previous = next;
}
requireMarkers(host, [
  '.get::<SocialGraphIndexProjectionFactory>()',
  'let projection_factory = selected_projection_factory(ctx)?;',
  'Selected Index mutation projection is unavailable',
  'Selected Iggy owner source fence is unavailable',
  'Selected Iggy neutral group receipt authority is unavailable',
  'SocialGraphIndexConsumer::prepare(\n                    ctx.db_clone(),\n                    projection_factory,\n                    source_fence,\n                    neutral_group,',
]);
assert.ok(host.indexOf('let projection_factory = selected_projection_factory(ctx)?;') < host.indexOf('.verified_contract_consumer_route()'));
assert.doesNotMatch(host, /in_process_index_mutation_projection|PostgresMutationStore/);
console.log('Selected Index mutation projection source contract passed');
