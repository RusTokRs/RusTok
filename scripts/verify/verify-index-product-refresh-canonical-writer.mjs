#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-product-refresh-canonical-writer] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

const writerPath = 'crates/modules/rustok-product/src/services/index_refresh_publication.rs';
const writer = requireMarkers(writerPath, [
  'pub enum ProductIndexRefreshContractTarget',
  'Locale {',
  'Variant {',
  'pub trait ProductIndexRefreshContract: EventContract',
  'fn product_index_refresh_target(&self) -> ProductIndexRefreshContractTarget',
  'pub enum ProductIndexRefreshPublicationError',
  'ContractMismatch',
  'CausationMismatch',
  'Conflict',
  'Unavailable',
  'pub struct ProductIndexRefreshCanonicalWriter',
  'publish_locale_once_in_transaction',
  'publish_variant_once_in_transaction',
  'event.product_index_refresh_target() != expected',
  'load_refresh_cause_actor(',
  'FROM product_index_refresh_causes WHERE root_event_id = $1',
  'None if self.legacy_outbox_causes',
  'load_legacy_product_root_actor(',
  'SysEvents::find_by_id(root_event_id)',
  'let envelope: EventEnvelope = serde_json::from_value(stored.payload)',
  '.validate_registered_schema()',
  'envelope.id != stored.id',
  'envelope.id != root_event_id',
  'envelope.event_type != stored.event_type',
  'envelope.tenant_id != tenant_id',
  'DomainEvent::ProductCreated',
  'DomainEvent::ProductUpdated',
  'DomainEvent::ProductPublished',
  'DomainEvent::ProductDeleted',
  'root_product_id != product_id',
  'Ok(envelope.actor_id)',
  'ContractEventEnvelope::new_with_envelope_id_and_causation(',
  '.publish_contract_once_in_tx(transaction, envelope)',
  'record.refresh_id()',
  'record.root_event_id()',
  'record.tenant_id()',
  'ContractEventWriteOnceError::Conflict',
  'ContractEventWriteOnceError::Unavailable',
]);

for (const forbidden of [
  'serde_json::Value',
  'OutboxTransport::',
  'EventTransport::',
  'IndexMutation',
  'index_entities',
  'index_links',
  'tokio::spawn',
  'sleep(',
  'loop {',
  'acknowledge(',
  'publish_contract(',
]) {
  if (writer.includes(forbidden)) {
    fail(`${writerPath} contains forbidden runtime or untyped coupling: ${forbidden}`);
  }
}

const services = requireMarkers('crates/modules/rustok-product/src/services/mod.rs', [
  'mod index_refresh_publication;',
  'ProductIndexRefreshCanonicalWriter',
  'ProductIndexRefreshContract',
  'ProductIndexRefreshContractTarget',
  'ProductIndexRefreshPublicationError',
]);
if (services.includes('pub mod index_refresh_publication')) {
  fail('the implementation module must remain private behind curated exports');
}

requireMarkers('crates/modules/rustok-product/src/lib.rs', [
  'ProductIndexRefreshCanonicalWriter',
  'ProductIndexRefreshContract',
  'ProductIndexRefreshContractTarget',
  'ProductIndexRefreshPublicationError',
]);

const cargo = read('crates/modules/rustok-product/Cargo.toml');
const serverFeatures = cargo.match(/^server\s*=\s*\[([^\]]+)\]/m)?.[1] ?? '';
for (const dependency of ['rustok-events', 'rustok-outbox-storage']) {
  const optionalWorkspaceDependency = `${dependency} = { workspace = true, optional = true }`;
  if (!cargo.includes(optionalWorkspaceDependency) || !serverFeatures.includes(`"dep:${dependency}"`)) {
    fail(`rustok-product must enable the workspace dependency ${dependency} in server mode`);
  }
}
if (cargo.includes('rustok-index')) {
  fail('rustok-product must not depend on rustok-index');
}

requireMarkers('crates/modules/rustok-product/docs/index-refresh-canonical-writer.md', [
  '`m20261203_000051_create_product_index_refresh_causes`',
  '`ProductIndexRefreshContract` extends the sealed',
  '`ContractMismatch`',
  '`CausationMismatch`',
  'id = correlation_id = refresh_id',
  'causation_id = root_event_id',
  'actor_id = actor recorded with the root event',
  'exact old `sys_events` envelope',
  'requires Product-owned evidence',
]);

console.log('[verify-index-product-refresh-canonical-writer] Product refresh canonical writer contract verified');
