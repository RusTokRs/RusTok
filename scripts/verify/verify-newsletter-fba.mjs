#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { maskRustNonCode } from './native-module-layout.mjs';

const owner = 'crates/modules/rustok-newsletter/';
const registryPath = 'contracts/newsletter-fba-registry.json';
const contractId = 'newsletter.campaign';
const portName = 'NewsletterCampaignPort';
const portSource = owner + 'ports/src/lib.rs';
const implSource = owner + 'src/ports/mod.rs';

export function verifyNewsletterFba({ root = new URL('../../', import.meta.url) } = {}) {
  const read = (path) => readFileSync(new URL(owner + path, root), 'utf8');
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
  const embedded = maskRustNonCode(read('ports/src/embedded.rs'));
  const trait = /pub trait NewsletterCampaignPort\b[^{}]*\{([^{}]+)\}/.exec(source)?.[1] ?? '';
  const operations = [...trait.matchAll(/\basync\s+fn\s+(\w+)\s*\(/g)].map(([, name]) => name);
  const module = maskRustNonCode(read('src/module.rs'));
  if (!/extensions\s*\.\s*insert\s*\(\s*rustok_newsletter_ports::embedded::NewsletterCampaignFactory\s*\(/.test(module) ||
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
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    verifyNewsletterFba();
    console.log('Newsletter campaign metadata and embedded host binding source verified');
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
