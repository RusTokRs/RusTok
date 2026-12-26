#!/usr/bin/env node

import { readFileSync } from 'node:fs';

const root = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const fail = (message) => {
  console.error(`[verify-commerce-tenant-locale-boundary] ${message}`);
  process.exit(1);
};

const rootManifest = read('modules.toml');
const exampleManifest = read('modules.toml.example');
const cargo = read('crates/modules/rustok-commerce/Cargo.toml');
const manifest = read('crates/modules/rustok-commerce/rustok-module.toml');
const lib = read('crates/modules/rustok-commerce/src/lib.rs');
const moduleSrc = read('crates/modules/rustok-commerce/src/module.rs');
const context = read('crates/modules/rustok-commerce/src/services/context.rs');
const tests = read('crates/modules/rustok-commerce/tests/context_service_test.rs');
const support = read('crates/modules/rustok-commerce/tests/support/mod.rs');
const evidence = read('crates/modules/rustok-commerce/docs/tenant-locale-owner-cutover.md');

if (cargo.includes('rustok-tenant') || /^tenant\s*=/m.test(manifest) ||
    moduleSrc.includes('"tenant",') || lib.includes('"tenant",')) {
  fail('Commerce cannot require a Tenant package or lifecycle edge');
}
for (const preset of [rootManifest, exampleManifest, read('modules.marketplace.toml'), read('modules.runtime-local.toml')]) {
  const deps = preset.match(/^commerce\s*=.*depends_on\s*=\s*\[([^\]]*)\]/m)?.[1];
  if (!deps || deps.includes('"tenant"')) fail('Commerce preset dependency drift');
}

for (const marker of [
  'storefront_languages: Option<StorefrontLanguages>',
  'bounded_language_read(',
  '.read_locale_policy(',
  'policy.validate()',
  'policy.default_locale.into_inner()',
  '.filter(|locale| locale.is_enabled)',
  'TenantLocale::new(value)',
  'tenant.locale_policy_invalid_default',
  '.filter(|locale| available_locales.contains(locale))',
  'requested_locale: admitted_locale.map(str::to_string)',
  'StoreContextError::TenantBoundary',
]) {
  if (!context.replace(/\s+/g, '').includes(marker.replace(/\s+/g, ''))) fail(`commerce tenant locale owner boundary missing ${marker}`);
}

for (const forbidden of [
  'in_process_tenant_storefront_ports(',
  'TenantService::new(',
  'tenant.default_locale',
  'tenant.locale_policy_default_mismatch',
  'SELECT default_locale FROM tenants',
  'SELECT locale FROM tenant_locales',
  'fn load_enabled_locales(',
  'ConnectionTrait',
  'Statement',
  `.replace('_', "-").to_ascii_lowercase()`,
]) {
  if (context.includes(forbidden)) fail(`commerce context retains tenant storage or locale authority through ${forbidden}`);
}

for (const marker of [
  'resolve_context_uses_owner_canonical_locale_tags',
  'resolve_context_uses_current_policy_after_a_tenant_default_switch',
  'resolve_context_rejects_foreign_or_invalid_locale_policy',
  'locale: Some("pt_br".to_string())',
  'assert_eq!(resolved.locale, "pt-BR")',
  'rustok_test_host::insert_language(',
  'rustok_test_host::disable_language(',
]) {
  if (!tests.includes(marker)) fail(`commerce tenant locale runtime regression missing ${marker}`);
}

if (!support.includes('rustok_test_host::create_project_schema(')) {
  fail('Commerce must use the embedded project schema');
}
const fixture = read('crates/utils/rustok-test-host/src/lib.rs');
for (const marker of [
  'schema.create_table_from_entity(tenant_locale::Entity)',
  'policy_revision: Set(0)',
  'updated_at: Set(now)',
]) {
  if (!fixture.includes(marker)) fail(`embedded language fixture missing ${marker}`);
}

for (const marker of [
  'Status: `source_only`',
  'Severity: `P1`',
  '`StorefrontLanguages`',
  '`LocalePolicyPort`',
  '`pt_br -> pt-BR`',
  'does not promote Commerce FBA/FFA status',
]) {
  if (!evidence.includes(marker)) fail(`commerce tenant locale evidence missing ${marker}`);
}

console.log('[verify-commerce-tenant-locale-boundary] Commerce consumes host-provided language settings with canonical locale semantics');
