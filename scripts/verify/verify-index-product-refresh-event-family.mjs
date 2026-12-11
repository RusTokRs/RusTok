#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const failures = [];
const need = (source, marker, label) => {
  if (!source.includes(marker)) failures.push(`${label}: missing ${marker}`);
};
const forbid = (source, marker, label) => {
  if (source.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
};

const eventPath = 'crates/libs/rustok-events/src/product_index_refresh.rs';
const contractPath = 'crates/libs/rustok-events/src/contract.rs';
const eventsLibPath = 'crates/libs/rustok-events/src/lib.rs';
const productBindingPath = 'crates/modules/rustok-product/src/services/index_refresh_event.rs';
const productRelayPath = 'crates/modules/rustok-product/src/services/index_refresh_relay.rs';
const productWriterPath = 'crates/modules/rustok-product/src/services/index_refresh_publication.rs';
const productModPath = 'crates/modules/rustok-product/src/services/mod.rs';
const digestPath = 'crates/libs/rustok-events/contracts/event-contract-digests.json';
const docsPath = 'crates/modules/rustok-product/docs/index-refresh-event-family.md';

for (const relative of [
  eventPath,
  contractPath,
  eventsLibPath,
  productBindingPath,
  productRelayPath,
  productWriterPath,
  productModPath,
  digestPath,
  docsPath,
]) {
  if (!fs.existsSync(path.join(root, relative))) failures.push(`missing ${relative}`);
}

if (failures.length > 0) {
  console.error('[verify-index-product-refresh-event-family] FAIL');
  failures.forEach((failure) => console.error(`- ${failure}`));
  process.exit(1);
}

const event = read(eventPath);
for (const marker of [
  'pub enum ProductIndexRefreshEvent',
  'LocaleRefreshRequested',
  'VariantRefreshRequested',
  '"product.index.locale_refresh_requested"',
  '"product.index.variant_refresh_requested"',
  'product_id: Uuid',
  'locale: String',
  'variant_id: Uuid',
  'source_version: u64',
  'PRODUCT_INDEX_REFRESH_EVENT_SCHEMA_VERSION: u16 = 1',
  'ContractEventPayload::ProductIndexRefresh(self)',
  'impl ValidateEvent for ProductIndexRefreshEvent',
]) need(event, marker, 'Product Index event family');
for (const forbidden of [
  'refresh_id:',
  'root_event_id:',
  'tenant_id:',
  'actor_id:',
  'causation_id:',
  'legacy',
  'V2',
  'v2',
]) forbid(event, forbidden, 'Product Index event payload');

const contract = read(contractPath);
for (const marker of [
  'ProductIndexRefreshEvent',
  '#[serde(rename = "product_index_refresh")]',
  'ProductIndexRefresh(ProductIndexRefreshEvent)',
  'Self::ProductIndexRefresh(event) => event.event_type()',
  'Self::ProductIndexRefresh(event) => event.schema_version()',
  'Self::ProductIndexRefresh(event) => event.validate()',
]) need(contract, marker, 'closed contract payload');

const eventsLib = read(eventsLibPath);
for (const marker of [
  'mod product_index_refresh;',
  'ProductIndexRefreshEvent',
  'product_index_refresh_event_schema(event_type)',
  '.chain(PRODUCT_INDEX_REFRESH_EVENT_SCHEMAS.iter())',
]) need(eventsLib, marker, 'event registry');

const productBinding = read(productBindingPath);
for (const marker of [
  'impl ProductIndexRefreshContract for ProductIndexRefreshEvent',
  'ProductIndexRefreshContractTarget::Locale',
  'ProductIndexRefreshContractTarget::Variant',
  'pub struct CanonicalProductIndexRefreshEventFactory;',
  'impl ProductIndexRefreshEventFactory for CanonicalProductIndexRefreshEventFactory',
  'record.product_id()',
  'record.locale().to_owned()',
  'record.variant_id()',
  'record.source_version()',
]) need(productBinding, marker, 'Product owner event binding');
for (const forbidden of [
  'Uuid::new_v4()',
  'root_event_id()',
  'refresh_id()',
]) forbid(productBinding, forbidden, 'Product event factory identity');

const productRelay = read(productRelayPath);
for (const marker of [
  'type LocaleEvent: ProductIndexRefreshContract;',
  'type VariantEvent: ProductIndexRefreshContract;',
  'self.factory.locale_event(&record)',
  'self.factory.variant_event(&record)',
  '.publish_locale_once_in_transaction(&transaction, &record, event)',
  '.publish_variant_once_in_transaction(&transaction, &record, event)',
]) need(productRelay, marker, 'durable relay binding');

const productWriter = read(productWriterPath);
for (const marker of [
  'record.refresh_id()',
  'record.root_event_id()',
  'ContractEventEnvelope::new_with_envelope_id_and_causation(',
  '.publish_contract_once_in_tx(transaction, envelope)',
  'ProductIndexRefreshContractTarget::Locale',
  'ProductIndexRefreshContractTarget::Variant',
]) need(productWriter, marker, 'canonical Product writer');

need(
  read(productModPath),
  'pub use index_refresh_event::CanonicalProductIndexRefreshEventFactory;',
  'Product service export',
);

// A changed fingerprint alone does not show that these two events were admitted.
const digest = JSON.parse(read(digestPath));
if (digest.format_version !== 1 ||
    ['registry', 'root_event', 'root_envelope', 'contract_payload', 'contract_envelope']
      .some((key) => !/^sha256:[0-9a-f]{64}$/.test(digest[key]))) {
  failures.push('the committed event-contract digest is not a canonical v1 artifact');
}
const ci = read('.github/workflows/index-contract-ci.yml');
for (const marker of [
  'cargo run --locked -p rustok-events --example event_contract_digests -- --write',
  'git diff --exit-code -- crates/libs/rustok-events/contracts/event-contract-digests.json',
  'cargo test --locked -p rustok-events --test canonical_contracts',
]) need(ci, marker, 'canonical digest and wire verification in CI');
need(
  read('crates/libs/rustok-events/tests/canonical_contracts.rs'),
  'fn product_index_refresh_envelopes_match_registered_wire_shapes()',
  'Product refresh wire coverage',
);

const docs = read(docsPath);
for (const marker of [
  'Status: `canonical_digest_verified_runtime_admission_pending`.',
  'product.index.locale_refresh_requested',
  'product.index.variant_refresh_requested',
  'id = correlation_id = refresh_id',
  'causation_id = root_event_id',
  'cargo run --locked -p rustok-events --example event_contract_digests -- --write',
]) need(docs, marker, 'Product Index event documentation');

if (failures.length > 0) {
  console.error('[verify-index-product-refresh-event-family] FAIL');
  failures.forEach((failure) => console.error(`- ${failure}`));
  process.exit(Math.min(failures.length, 255));
}

console.log('[verify-index-product-refresh-event-family] PASS typed_family=true canonical_factory=true canonical_digest_ci=true');
