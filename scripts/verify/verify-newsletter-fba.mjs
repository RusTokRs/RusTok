#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { maskRustNonCode } from './native-module-layout.mjs';
import { cargoFeatureGraph } from '../ci/modules-manifest-features.mjs';

const owner = 'crates/modules/rustok-newsletter/';
const registryPath = 'contracts/newsletter-fba-registry.json';
const contractId = 'newsletter.campaign';
const portName = 'NewsletterCampaignPort';
const portSource = owner + 'ports/src/lib.rs';
const implSource = owner + 'src/ports/mod.rs';

// Check the minimal server feature, not the default profile: another
// default feature must not accidentally hide a missing Newsletter edge.
function requireMigrationFeature(read, manifest, feature, required) {
  const graph = cargoFeatureGraph(read(manifest));
  const pending = [feature];
  const reachable = new Set();
  while (pending.length) {
    const name = pending.pop();
    if (reachable.has(name)) continue;
    reachable.add(name);
    pending.push(...(graph.get(name) ?? []));
  }
  if (!graph.has(feature) || !reachable.has(required)) {
    throw new Error(`Newsletter migration wiring: ${manifest} [features].${feature} must enable ${required}`);
  }
}

function verifyNewsletterMigrationWiring(read) {
  requireMigrationFeature(read, 'apps/server/Cargo.toml',
    'mod-newsletter', 'rustok-installer-persistence/newsletter-schema');
  requireMigrationFeature(read, 'crates/utils/rustok-installer-persistence/Cargo.toml',
    'newsletter-schema', 'rustok-migrations/newsletter-schema');
  requireMigrationFeature(read, 'crates/utils/rustok-migrations/Cargo.toml',
    'newsletter-schema', 'dep:rustok-newsletter');
  requireMigrationFeature(read, `${owner}Cargo.toml`,
    'migrations', 'dep:sea-orm-migration');

  const inventory = read('crates/utils/rustok-migrations/src/lib.rs');
  const masked = maskRustNonCode(inventory);
  const beginning = /\bfn\s+module_migration_sources\s*\([^)]*\)[^{]*\{/.exec(masked);
  if (!beginning) throw new Error('Newsletter migration wiring: canonical inventory is missing');
  const from = beginning.index + beginning[0].length;
  let to = from, depth = 1;
  for (; to < masked.length && depth > 0; to++) {
    if (masked[to] === '{') depth++;
    else if (masked[to] === '}') depth--;
  }
  const source = masked.slice(from, to);
  const ownerEntries = [...source.matchAll(
    /#\s*\[\s*cfg\s*\(\s*feature\s*=\s*\)\s*\]\s*super::ModuleMigrationSource::from_source\s*\(\s*rustok_newsletter::migrations::MODULE_SLUG\s*,\s*&rustok_newsletter::migrations::NewsletterMigrationSource\s*,?\s*\)/g,
  )];
  const entry = ownerEntries[0];
  if (ownerEntries.length !== 1 ||
      !/^#\s*\[\s*cfg\s*\(\s*feature\s*=\s*"newsletter-schema"\s*\)\s*\]/.test(
        inventory.slice(from + entry.index, from + entry.index + entry[0].length),
      )) {
    throw new Error('Newsletter migration wiring: canonical inventory must select the Newsletter owner source once');
  }
}

export function verifyNewsletterFba({ root = new URL('../../', import.meta.url) } = {}) {
  const readRoot = (path) => readFileSync(new URL(path, root), 'utf8');
  const read = (path) => readRoot(owner + path);
  const registry = JSON.parse(read(registryPath));
  if (registry.schema_version !== 1 || registry.module !== 'newsletter' ||
      registry.role !== 'provider' || registry.contract_id !== contractId ||
      Object.hasOwn(registry, 'contract_version')) {
    throw new Error('Newsletter campaign registry contract identity drift');
  }
  const provider = read('rustok-module.toml').split('[fba.provider]')[1]?.split(/^\[/m)[0] ?? '';
  const ids = [...provider.matchAll(/^[ \t]*contract_id\s*=\s*"([^"]+)"[ \t]*$/gm)];
  if (ids.length !== 1 || ids[0][1] !== contractId ||
      !provider.includes(`registry = "${registryPath}"`) ||
      /^[ \t]*contract_version\s*=/m.test(provider)) {
    throw new Error('Newsletter manifest must resolve one current campaign contract');
  }
  if (registry.status !== 'in_progress' || !provider.includes('status = "in_progress"') ||
      registry.runtime_evidence?.status !== 'embedded_host_tested' ||
      registry.runtime_evidence?.host_registration !== 'module_runtime_extension' ||
      registry.runtime_evidence?.port_context_policy !== 'tenant_user_permissions_module_policy_and_deadline' ||
      !Array.isArray(registry.consumers) || registry.consumers.length ||
      /^[ \t]*(runtime_profile|fallback_profiles|degraded_modes)\s*=/m.test(provider)) {
    throw new Error('Newsletter campaign registry must not claim production readiness');
  }
  const source = maskRustNonCode(read('ports/src/lib.rs'));
  const implementation = maskRustNonCode(read('src/ports/mod.rs'));
  const embedded = maskRustNonCode(read('embedded/src/lib.rs'));
  const portableCargo = read('ports/Cargo.toml');
  const nativeCargo = read('embedded/Cargo.toml');
  if (/^\s*(rustok-core|sea-orm|rustok-newsletter-embedded)\s*[.=]/m.test(portableCargo) ||
      /rustok-api\/runtime|features\s*=\s*\[[^\]]*"(?:runtime|server)"/.test(portableCargo) ||
      /\bmod\s+embedded\b/.test(source)) {
    throw new Error('Newsletter portable package must not link native host registration');
  }
  if (!/^rustok-newsletter-ports\s*[.=]/m.test(nativeCargo) ||
      /^rustok-newsletter\s*[.=]/m.test(nativeCargo)) {
    throw new Error('Newsletter native bridge must use portable contracts without owner runtime');
  }
  const trait = /pub trait NewsletterCampaignPort\b[^{}]*\{([^{}]+)\}/.exec(source)?.[1] ?? '';
  const operations = [...trait.matchAll(/\basync\s+fn\s+(\w+)\s*\(/g)].map(([, name]) => name);
  const module = maskRustNonCode(read('src/module.rs'));
  if (!/extensions\s*\.\s*insert\s*\(\s*rustok_newsletter_embedded::NewsletterCampaignFactory\s*\(/.test(module) ||
      !/pub fn campaign_port_from_host\s*\(/.test(embedded) ||
      !implementation.includes('shared_get::<SharedModuleEffectivePolicyReader>()?')) {
    throw new Error('Newsletter campaign host registration drift');
  }
  const [port] = registry.ports ?? [];
  if (registry.ports?.length !== 1 || !port || port.name !== portName ||
      port.owner !== 'newsletter' || port.source !== portSource ||
      port.package !== 'rustok-newsletter-ports' || port.implementation_source !== implSource ||
      port.implementation !== 'CampaignPortImpl' ||
      !implementation.includes('impl NewsletterCampaignPort for CampaignPortImpl') ||
      !operations.length || JSON.stringify(operations) !== JSON.stringify(port.operations) ||
      new RegExp(`\\b${portName}\\b`).test(maskRustNonCode(read('src/lib.rs')))) {
    throw new Error('Newsletter campaign registry does not match the owner port surface');
  }
  verifyNewsletterMigrationWiring(readRoot);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    verifyNewsletterFba();
    console.log('Newsletter campaign metadata, embedded host binding and migration wiring verified');
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
