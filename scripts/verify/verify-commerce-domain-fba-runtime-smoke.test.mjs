import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { commerceDomainModules, CommerceDomainFbaRuntimeSmokeError, verifyCommerceDomainFbaRuntimeSmoke } from './verify-commerce-domain-fba-runtime-smoke.mjs';

const repoRoot = process.cwd();
const files = commerceDomainModules.flatMap((module) => {
  const portBase = `crates/modules/rustok-${module}/src/ports`;
  const portsFiles = fs.existsSync(path.join(repoRoot, `${portBase}.rs`))
    ? [`${portBase}.rs`]
    : fs.readdirSync(path.join(repoRoot, portBase), { withFileTypes: true })
        .filter((entry) => entry.isFile() && entry.name.endsWith('.rs'))
        .map((entry) => `${portBase}/${entry.name}`);
  return [
    `crates/modules/rustok-${module}/contracts/${module}-fba-registry.json`,
    `crates/modules/rustok-${module}/contracts/evidence/${module}-runtime-contract-smoke.json`,
    ...portsFiles,
  ];
}).concat([
  'crates/modules/rustok-product/contracts/evidence/product-runtime-fallback-smoke.json',
  'crates/modules/rustok-commerce/contracts/commerce-fba-registry.json',
  'crates/modules/rustok-commerce/contracts/evidence/commerce-domain-provider-invocation-trace.json',
  'crates/modules/rustok-commerce/src/fba.rs',
  'crates/modules/rustok-commerce/src/services/checkout_plan_builder.rs',
  'crates/modules/rustok-commerce/src/services/staged_checkout.rs',
  'crates/modules/rustok-commerce/src/services/checkout_stage_pipeline_owner_ports.rs',
  'crates/modules/rustok-commerce/src/services/checkout_finalization.rs',
  'crates/modules/rustok-commerce/src/services/checkout_compensation_owner_ports.rs',
  'crates/modules/rustok-commerce/src/controllers/store/carts.rs',
  'crates/modules/rustok-commerce/src/graphql/query.rs',
  'crates/modules/rustok-commerce/src/graphql/mutations/cart.rs',
  'crates/modules/rustok-commerce/src/controllers/store/checkout.rs',
  'crates/modules/rustok-commerce/src/graphql/mutations/checkout.rs',
  'crates/modules/rustok-commerce/src/storefront_checkout_runtime.rs',
  'crates/modules/rustok-commerce/src/controllers/store/products.rs',
  'crates/modules/rustok-commerce/src/graphql/mutations/pricing.rs',
  'crates/modules/rustok-commerce/admin/src/transport/native_server_adapter_ssr.rs',
  'crates/modules/rustok-commerce/src/storefront_checkout_pricing.rs',
  'crates/modules/rustok-commerce/src/graphql/mutations/helpers.rs',
  'crates/modules/rustok-commerce/src/controllers/store/mod.rs',
  'crates/modules/rustok-commerce/src/storefront_cart_runtime.rs',
  'crates/modules/rustok-commerce/src/controllers/store/line_item_resolution.rs',
  'crates/modules/rustok-cart/src/services/cart.rs',
  'crates/modules/rustok-cart/src/services/cart/pricing.rs',
  'crates/modules/rustok-cart/src/services/cart/helpers.rs',
  'crates/modules/rustok-cart/src/owner_ports.rs',
  'crates/modules/rustok-cart/src/error.rs',
]);

function fixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'commerce-domain-fba-'));
  for (const file of files) {
    const target = path.join(root, file);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.copyFileSync(path.join(repoRoot, file), target);
  }
  return root;
}

function expectFailure(root, pattern) {
  try {
    verifyCommerceDomainFbaRuntimeSmoke({ root });
  } catch (error) {
    if (error instanceof CommerceDomainFbaRuntimeSmokeError && pattern.test(error.message)) return;
    throw error;
  }
  throw new Error(`expected verification failure matching ${pattern}`);
}

verifyCommerceDomainFbaRuntimeSmoke();

const missingPolicy = fixture();
const productPorts = path.join(missingPolicy, 'crates/modules/rustok-product/src/ports/catalog_read.rs');
fs.writeFileSync(productPorts, fs.readFileSync(productPorts, 'utf8').replaceAll('context.require_policy(PortCallPolicy::read())?;', '/* policy removed */'));
expectFailure(missingPolicy, /product\.read_product_projection source marker missing/);

const missingReservationProof = fixture();
const inventoryPorts = path.join(missingReservationProof, 'crates/modules/rustok-inventory/src/ports.rs');
fs.writeFileSync(inventoryPorts, fs.readFileSync(inventoryPorts, 'utf8').replace(
  '.find_variant_info_for_reservation(',
  '.read_variant_reference_in_tx(',
));
expectFailure(missingReservationProof, /inventory\.reserve_inventory_by_identity source marker missing: \.find_variant_info_for_reservation/);

const missingMode = fixture();
const taxSmokePath = path.join(missingMode, 'crates/modules/rustok-tax/contracts/evidence/tax-runtime-contract-smoke.json');
const taxSmoke = JSON.parse(fs.readFileSync(taxSmokePath, 'utf8'));
taxSmoke.degraded_modes = [];
fs.writeFileSync(taxSmokePath, `${JSON.stringify(taxSmoke, null, 2)}\n`);
expectFailure(missingMode, /tax invocation trace degraded mode drift/);

const consumerDrift = fixture();
const tracePath = path.join(consumerDrift, 'crates/modules/rustok-commerce/contracts/evidence/commerce-domain-provider-invocation-trace.json');
const trace = JSON.parse(fs.readFileSync(tracePath, 'utf8'));
trace.modules.find((entry) => entry.provider_module === 'product').consumer_degraded_modes = ['show_product_refresh_required'];
fs.writeFileSync(tracePath, `${JSON.stringify(trace, null, 2)}\n`);
expectFailure(consumerDrift, /product invocation trace consumer degraded mode drift/);

const missingRuntimeEntrypoint = fixture();
const fbaPath = path.join(missingRuntimeEntrypoint, 'crates/modules/rustok-commerce/src/fba.rs');
fs.writeFileSync(
  fbaPath,
  fs.readFileSync(fbaPath, 'utf8').replace('pub fn commerce_domain_provider_invocation_trace', 'fn commerce_domain_provider_invocation_trace'),
);
expectFailure(missingRuntimeEntrypoint, /commerce fba\.rs must publish an invocation trace parser/);

const missingLookupHelper = fixture();
const lookupFbaPath = path.join(missingLookupHelper, 'crates/modules/rustok-commerce/src/fba.rs');
fs.writeFileSync(
  lookupFbaPath,
  fs.readFileSync(lookupFbaPath, 'utf8').replace('pub fn provider_entry(', 'fn provider_entry('),
);
expectFailure(missingLookupHelper, /commerce fba\.rs missing typed lookup helper/);

const identitySurfaces = ['product', 'pricing', 'customer', 'inventory', 'cart', 'tax'].flatMap((module) => [
  [`crates/modules/rustok-${module}/contracts/${module}-fba-registry.json`,
    (value) => value, `${module} runtime smoke contract identity drift`],
  [`crates/modules/rustok-${module}/contracts/evidence/${module}-runtime-contract-smoke.json`,
    (value) => value, `${module} runtime smoke contract identity drift`],
  // Tax is a Cart dependency, not a direct Commerce provider.
  ...(module === 'tax' ? [] : [[
    'crates/modules/rustok-commerce/contracts/commerce-fba-registry.json',
    (value) => value.providers.find((entry) => entry.module === module), `${module} commerce registry contract identity drift`,
  ]]),
  ['crates/modules/rustok-commerce/contracts/evidence/commerce-domain-provider-invocation-trace.json',
    (value) => value.modules.find((entry) => entry.provider_module === module), `${module} invocation trace contract identity drift`],
]);
identitySurfaces.push([
  'crates/modules/rustok-product/contracts/evidence/product-runtime-fallback-smoke.json',
  (value) => value, 'product runtime fallback smoke contract identity drift',
]);
for (const [file, select, message] of identitySurfaces) {
  const pattern = new RegExp(message);

  const root = fixture();
  try {
    const filePath = path.join(root, file);
    const value = JSON.parse(fs.readFileSync(filePath, 'utf8'));
    const entry = select(value);
    const retiredSuffix = entry.contract_id === 'cart.checkout' ? 'v2' : 'v1';
    entry.contract_version = `${entry.contract_id}.${retiredSuffix}`;
    fs.writeFileSync(filePath, JSON.stringify(value));
    expectFailure(root, pattern);

    entry.contract_id = entry.contract_version;
    delete entry.contract_version;
    fs.writeFileSync(filePath, JSON.stringify(value));
    expectFailure(root, pattern);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

console.log('commerce-domain FBA runtime smoke fixture regressions passed');
