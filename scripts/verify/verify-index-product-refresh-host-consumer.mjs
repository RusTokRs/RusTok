#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relativePath) => fs.readFileSync(path.join(root, relativePath), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-product-refresh-host-consumer] ${message}`);
  process.exit(1);
};
const requireMarker = (source, marker, label) => {
  if (!source.includes(marker)) fail(`${label} is missing ${marker}`);
};

const bridge = read('crates/modules/rustok-distribution/src/product_index/refresh_event.rs');
const productOwner = read('crates/modules/rustok-product/src/module.rs');
const host = read('apps/server/src/services/product_index_refresh_worker.rs');
const bootstrap = read('apps/server/src/services/server_bootstrap.rs');
const eventsRuntime = read('crates/modules/rustok-events-module/embedded/src/cursor_admission.rs') + read('crates/modules/rustok-events-module/src/event_runtime.rs');
const deliveryBoundary = read('crates/modules/rustok-events-module/embedded/src/contract_consumer.rs');
const genericWorker = read('crates/modules/rustok-index/src/application/source_refresh_event.rs');
const workflow = read('.github/workflows/index-contract-ci.yml');

for (const marker of [
  'RUSTOK_PRODUCT_INDEX_REFRESH_CONSUMER_ENABLED',
  'PRODUCT_INDEX_REFRESH_TOPIC: &str = "domain"',
  'PRODUCT_INDEX_REFRESH_CONSUMER_GROUP: &str = "rustok-product-index-refresh"',
  'fn persistent_event_consumers(',
  '&[PRODUCT_INDEX_REFRESH_CONSUMER]',
]) {
  requireMarker(productOwner, marker, 'Product owner persistent consumer declaration');
}

for (const marker of [
  'register_index_mutation_event(',
  'PRODUCT_INDEX_LOCALE_REFRESH_REQUESTED_EVENT_TYPE',
  'PRODUCT_INDEX_VARIANT_REFRESH_REQUESTED_EVENT_TYPE',
]) {
  requireMarker(bridge, marker, 'distribution Product refresh host bridge');
}

for (const marker of [
  'PRODUCT_INDEX_REFRESH_CONSUMER_ENABLED_ENV as ENABLE_ENV',
  'persistent_consumer_enabled(PRODUCT_INDEX_REFRESH_CONSUMER)',
  'PRODUCT_INDEX_REFRESH_TOPIC',
  'PRODUCT_INDEX_REFRESH_CONSUMER_GROUP',
  'ContractConsumer',
  'ContractDelivery::Event',
  'ContractDelivery::DecodeFailure',
  'persist_index_source_refresh(',
  'ProductIndexRefreshEvent::LocaleRefreshRequested',
  'ProductIndexRefreshEvent::VariantRefreshRequested',
  'product_index_refresh_delivery_from_envelope(',
  'PostgresMutationStore::new(',
  'runtime.group.acknowledge(&consumed)',
  'SharedIndexSchemaRegistry',
  'SharedIndexSourceRegistry',
  'SharedIndexMutationEventRegistry',
  'runtime.schemas.registry()',
  'record_retry(METRICS_CONSUMER, STAGE_PROCESS)',
  'StopHandle',
  'rustok_events_module::receive_delivery_until_stop(',
  'source offset remains uncommitted',
]) {
  requireMarker(host, marker, 'server Product refresh host consumer');
}

for (const marker of [
  'pub struct ContractEventDelivery(Arc<ConsumedContractEvent>);',
  'self.group.acknowledge(&delivery.0).await',
  'self.group.receive_delivery().await?',
]) {
  requireMarker(deliveryBoundary, marker, 'Events opaque contract delivery boundary');
}

const receive = eventsRuntime.split('pub async fn receive_delivery_until_stop<T>(')[1]?.split('pub async fn open_iggy_transport(')[0] ?? '';
const admission = receive.indexOf('may_admit_next_worker_operation(stop)');
const poll = receive.indexOf('result = receive => result');
const recheck = receive.lastIndexOf('may_admit_next_worker_operation(stop)');
if (admission < 0 || poll <= admission || recheck <= poll || !receive.includes('biased;')) {
  fail('Events must fence receive before polling and after delivery readiness');
}

for (const forbidden of [
  'rustok_distribution::product_index',
  'move_to_dlq(',
  'PersistentContractConsumerGroup',
  'ConsumedContractEvent',
  'connector_metadata',
  'type Token = ContractEventDelivery;',
  'legacy',
  'fallback',
  'product.index.product-locale-refresh-v1',
  'rustok-product.product-replay',
]) {
  if (host.includes(forbidden)) {
    fail(`server Product refresh consumer contains forbidden second-path marker: ${forbidden}`);
  }
}

requireMarker(
  bootstrap,
  'product_index_refresh_worker::start_product_index_refresh_worker_if_enabled(&runtime_ctx)',
  'server bootstrap',
);

const persistPosition = genericWorker.indexOf('let outcome = persist_index_source_refresh(');
const acknowledgePosition = genericWorker.indexOf('.acknowledge(');
const persistImplementation = genericWorker.indexOf('pub async fn persist_index_source_refresh');
if (persistPosition === -1 || acknowledgePosition <= persistPosition
    || persistImplementation === -1
    || genericWorker.indexOf('.apply_replay_mutation(', persistImplementation) === -1) {
  fail('generic source refresh worker no longer preserves durable apply-before-ack ordering');
}

for (const marker of [
  'verify-index-product-refresh-host-consumer.mjs',
  'apps/server/src/services/product_index_refresh_worker.rs',
  'cargo check --locked -p rustok-server --no-default-features --features mod-product --lib',
  'cargo test --locked -p rustok-server --no-default-features --features mod-product product_index_refresh_worker::tests --lib',
]) {
  requireMarker(workflow, marker, 'Index Contract CI');
}

console.log('[verify-index-product-refresh-host-consumer] Product refresh broker/host consumption boundary verified');
