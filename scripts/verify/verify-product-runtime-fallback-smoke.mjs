#!/usr/bin/env node

import { isCurrentProductCatalogContract, productCatalogContractId } from './lib/product-fba-contract.mjs';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const root = process.env.PRODUCT_FBA_ROOT
  ? pathToFileURL(`${resolve(process.env.PRODUCT_FBA_ROOT)}/`)
  : new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const json = (path) => JSON.parse(read(path));
const fail = (message) => {
  console.error(`[verify-product-runtime-fallback-smoke] ${message}`);
  process.exit(1);
};
const sameSet = (actual, expected) =>
  Array.isArray(actual) &&
  Array.isArray(expected) &&
  actual.length === expected.length &&
  expected.every((item) => actual.includes(item));

function functionBody(source, name) {
  const signature = new RegExp(`async\\s+fn\\s+${name}\\s*\\(`, 'g');
  let match;
  while ((match = signature.exec(source)) !== null) {
    const semicolon = source.indexOf(';', match.index);
    const open = source.indexOf('{', match.index);
    if (open < 0 || (semicolon >= 0 && semicolon < open)) continue;
    let depth = 0;
    for (let index = open; index < source.length; index += 1) {
      if (source[index] === '{') depth += 1;
      if (source[index] === '}' && --depth === 0) {
        return source.slice(open + 1, index);
      }
    }
  }
  return null;
}

function assertOrdered(body, markers, operation) {
  let previous = -1;
  for (const marker of markers) {
    const index = body.indexOf(marker, previous + 1);
    if (index < 0) {
      if (!body.includes(marker)) fail(`${operation} source marker missing: ${marker}`);
      fail(`${operation} source marker order drift: ${marker}`);
    }
    previous = index;
  }
}

const registryPath = 'crates/modules/rustok-product/contracts/product-fba-registry.json';
const smokePath = 'crates/modules/rustok-product/contracts/evidence/product-runtime-fallback-smoke.json';
const registry = json(registryPath);
const smoke = json(smokePath);
const contractSmoke = json('crates/modules/rustok-product/contracts/evidence/product-runtime-contract-smoke.json');
const packageJson = json('package.json');
const workspaceModules = read('modules.toml');
const moduleManifest = read('crates/modules/rustok-product/rustok-module.toml');
const publishedPorts = read('crates/modules/rustok-product/ports/src/ports.rs');
const publishedTypes = read('crates/modules/rustok-product/ports/src/types.rs');
const catalogRead = read('crates/modules/rustok-product/src/ports/catalog_read.rs');
const diagnostics = read('crates/modules/rustok-product/src/ports/diagnostics.rs');
const catalogReadTypes = read('crates/modules/rustok-product/src/ports/types.rs');
const readme = read('crates/modules/rustok-product/README.md');
const docsReadme = read('crates/modules/rustok-product/docs/README.md');
const plan = read('crates/modules/rustok-product/docs/implementation-plan.md');
const central = read('docs/modules/registry.md');

if (registry.status !== 'boundary_ready') fail('product registry must be boundary_ready for fallback smoke evidence');
if (smoke.schema_version !== 1 || smoke.module !== 'product') fail('runtime smoke identity drift');
if (smoke.status !== 'no_compile_executable_runtime_fallback_smoke') fail('runtime smoke status drift');
if (smoke.generated_from !== registryPath) fail('runtime smoke source drift');
if (smoke.runner !== 'scripts/verify/verify-product-runtime-fallback-smoke.mjs') fail('runtime smoke runner drift');
if (![registry, smoke, contractSmoke].every(isCurrentProductCatalogContract)) fail('Product catalog contract identity drift');
if (registry.evidence?.runtime_fallback_smoke !== smokePath) fail('registry runtime fallback smoke path drift');
if (registry.evidence?.runtime_fallback_smoke_runner !== smoke.runner) fail('registry runtime fallback runner drift');
if (!sameSet(smoke.profiles, registry.contract_tests.fallback_smoke.profiles)) fail('runtime smoke profile drift');
if (!sameSet(smoke.profiles, contractSmoke.fallback_profiles)) fail('runtime fallback profiles must mirror contract smoke');
if (registry.contract_tests.fallback_smoke.status !== 'planned_runtime_pending') {
  fail('fallback smoke must remain planned_runtime_pending until an external adapter executes');
}
if (registry.consumers.some((consumer) => consumer.module === 'pricing')) {
  fail('pricing must not be declared as a ProductCatalogReadPort consumer');
}
for (const staleMode of [
  'use_cart_product_snapshot',
  'show_product_refresh_required',
  'skip_product_enrichment',
  'graphql_checkout_compat',
  'graphql_storefront_compat',
]) {
  if (JSON.stringify(registry).includes(staleMode) || JSON.stringify(smoke).includes(staleMode)) {
    fail(`product fallback metadata declares nonexistent runtime mode/profile: ${staleMode}`);
  }
}
if (
  !workspaceModules.includes(
    'product = { crate = "rustok-product", source = "path", path = "crates/modules/rustok-product", depends_on = ["taxonomy"] }',
  )
) {
  fail('modules.toml product module metadata drift');
}
if (/^[ \t]*contract_version\s*=/m.test(moduleManifest)) fail('product manifest must use only the current contract identity');
for (const marker of [
  'slug = "product"',
  'ui_classification = "dual_surface"',
  '[fba.provider]',
  'registry = "contracts/product-fba-registry.json"',
  `contract_id = "${productCatalogContractId}"`,
  'context = "rustok_api::ports::PortContext"',
  'error = "rustok_api::ports::PortError"',
]) {
  if (!moduleManifest.includes(marker)) fail(`product module manifest FBA marker drift: ${marker}`);
}

const scripts = packageJson.scripts ?? {};
if (scripts['verify:product:runtime-fallback-smoke'] !== 'node scripts/verify/verify-product-runtime-fallback-smoke.mjs') {
  fail('package.json product runtime fallback verify script drift');
}
if (
  scripts['test:verify:product:runtime-fallback-smoke'] !==
  'node scripts/verify/verify-product-runtime-fallback-smoke.test.mjs'
) {
  fail('package.json product runtime fallback fixture test script drift');
}
if (!scripts['verify:ecommerce:fba']?.includes('npm run verify:product:runtime-fallback-smoke')) {
  fail('package.json ecommerce FBA verify aggregate lacks product runtime fallback smoke');
}
if (!scripts['test:verify:ecommerce:fba']?.includes('npm run test:verify:product:runtime-fallback-smoke')) {
  fail('package.json ecommerce FBA fixture aggregate lacks product runtime fallback smoke test');
}

for (const profile of registry.contract_tests.fallback_smoke.profiles) {
  if (!smoke.smoke_cases.some((entry) => entry.profile === profile && entry.execution_status === 'no_compile_executable_locked')) {
    fail(`runtime smoke missing executable no-compile profile ${profile}`);
  }
}

for (const [source, marker] of [
  [publishedPorts, 'trait ProductCatalogReadPort'],
  [publishedTypes, 'const MAX_PUBLISHED_PRODUCTS_PER_PAGE: u64 = 48'],
  [catalogRead, 'impl ProductCatalogReadPort for crate::CatalogService'],
  [catalogReadTypes, 'fn validate_published_products_request'],
  [diagnostics, 'fn parse_port_tenant_id'],
  [diagnostics, 'fn product_error_to_port_error'],
  [diagnostics, 'PortError::validation'],
  [diagnostics, 'PortError::unavailable'],
  [diagnostics, 'PortError::not_found'],
]) {
  if (!source.includes(marker)) fail(`runtime smoke source missing ${marker}`);
}

for (const marker of [
  '#[cfg(test)]',
  'fn product_read_ports_require_deadline_policy()',
  'fn product_port_tenant_scope_requires_uuid_context()',
  'fn published_products_request_enforces_bounded_pagination()',
  'fn commerce_errors_map_to_typed_product_port_errors()',
]) {
  if (!catalogRead.includes(marker)) fail(`runtime test harness source missing ${marker}`);
}

const readBody = functionBody(catalogRead, 'read_product_projection');
if (!readBody) fail('read_product_projection implementation body missing');
assertOrdered(
  readBody,
  [
    '.require_policy(PortCallPolicy::read())',
    'parse_port_tenant_id(&context, owner_operation)?',
    'request.locale.as_deref().unwrap_or(context.locale.as_str())',
    'self.get_product_for_catalog_read(',
    'request.fallback_locale.as_deref()',
    '&context,',
    'product_error_to_port_error(&context, owner_operation, error)',
  ],
  'read_product_projection',
);

const listBody = functionBody(catalogRead, 'list_published_products');
if (!listBody) fail('list_published_products implementation body missing');
assertOrdered(
  listBody,
  [
    '.require_policy(PortCallPolicy::read())',
    'validate_published_products_request(&context, owner_operation, &request)?',
    'parse_port_tenant_id(&context, owner_operation)?',
    'request.locale.as_deref().unwrap_or(context.locale.as_str())',
    'self.list_published_products_with_locale_fallback(',
    'request.public_channel_slug.as_deref()',
    'product_error_to_port_error(&context, owner_operation, error)',
  ],
  'list_published_products',
);

for (const consumer of registry.consumers) {
  if (!consumer.fallback_profiles?.every((profile) => smoke.profiles.includes(profile))) {
    fail(`${consumer.module} consumer fallback profile missing from runtime smoke`);
  }
}

if (!plan.includes('- FBA status: `boundary_ready`')) fail('local plan FBA status drift');
if (!plan.includes(smokePath)) fail('local plan lacks runtime fallback smoke evidence');
if (!plan.includes('Product runtime contract, commerce transport, and module metadata remain synchronized.')) {
  fail('local plan product runtime/transport/metadata sync marker drift');
}
for (const marker of [
  'ProductCatalogReadPort` / `product.catalog_read`',
  'implementation has live PostgreSQL execution evidence',
  '`rustok-ai` consumer has live unavailable/deadline degraded-path evidence',
  'Commerce checkout currently treats Product as a hard dependency',
]) {
  if (!readme.includes(marker)) fail(`product README lacks FBA marker: ${marker}`);
}
for (const marker of [
  '`ProductCatalogReadPort` / `product.catalog_read`',
  '`boundary_ready`',
  '`transport_verified`',
  'npm.cmd run verify:product:runtime-fallback-smoke',
  'npm.cmd run test:verify:product:runtime-fallback-smoke',
  'npm.cmd run verify:ecommerce:fba',
  'npm.cmd run test:verify:ecommerce:fba',
]) {
  if (!docsReadme.includes(marker)) fail(`product docs README lacks FBA marker: ${marker}`);
}
if (!central.includes('| `product` | admin + storefront | `in_progress` | `boundary_ready`')) {
  fail('central readiness board product status drift');
}
if (!central.includes(smokePath)) fail('central readiness board lacks runtime fallback smoke evidence');
if (central.includes('все шесть FBA status остаются `in_progress` до live provider execution')) {
  fail('central commerce-domain FBA batch summary still claims product is in_progress');
}

console.log('[verify-product-runtime-fallback-smoke] Product no-compile runtime fallback smoke is executable and source-locked');
