import { readFileSync } from 'node:fs';
import { validateProviderRegistryBaseline } from './lib/fba-registry-validation.mjs';
import { requirePortSurface } from './lib/rust-public-surface.mjs';

const root = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const json = (path) => JSON.parse(read(path));
const fail = (message) => { console.error(`[verify-region-fba] ${message}`); process.exit(1); };
const sameSet = (actual, expected) => Array.isArray(actual) && Array.isArray(expected) && actual.length === expected.length && expected.every((item) => actual.includes(item));

const registryPath = 'crates/modules/rustok-region/contracts/region-fba-registry.json';
const evidencePath = 'crates/modules/rustok-region/contracts/evidence/region-contract-test-static-matrix.json';
const registry = json(registryPath);
const evidence = json(evidencePath);
const runtimeOrderSmoke = json(registry.evidence.runtime_order_smoke);
const manifest = read('crates/modules/rustok-region/rustok-module.toml');
const plan = read('crates/modules/rustok-region/docs/implementation-plan.md');
const central = read('docs/modules/registry.md');
const lib = read('crates/modules/rustok-region/src/lib.rs');
const ports = read(registry.in_process_provider_impl.source);
const contract = read('crates/modules/rustok-region/ports/src/lib.rs');

const contractId = 'region.read_projection';
try {
  validateProviderRegistryBaseline({
    registry,
    expectedModule: 'region',
    expectedContractId: contractId,
    allowedStatuses: ['in_progress', 'boundary_ready'],
  });
} catch (error) {
  fail(error.message);
}
const [port] = registry.ports ?? [];
if (!port || port.name !== 'RegionReadPort') fail('RegionReadPort missing');
if (port.owner !== 'region' || Object.hasOwn(port, 'contract_id') || Object.hasOwn(port, 'contract_version')) {
  fail('RegionReadPort must use the owner registry identity');
}
for (const op of ['read_region', 'list_regions_for_tenant']) {
  if (!port.operations.includes(op)) fail(`port lacks ${op}`);
}
const policyPort = registry.ports.find((entry) => entry.name === 'RegionTaxPolicyReadPort');
if (!policyPort || policyPort.owner !== 'region' || !sameSet(policyPort.operations, ['read_tax_policy']) || policyPort.context !== 'rustok_api::ports::PortContext' || policyPort.error !== 'rustok_api::ports::PortError' || policyPort.deadline_required !== true || policyPort.idempotency_required !== false || policyPort.semantics !== 'read_only') fail('Region tax policy contract drift');
if (port.context !== 'rustok_api::ports::PortContext' || port.error !== 'rustok_api::ports::PortError') fail('context/error drift');
if (port.deadline_required !== true || port.idempotency_required !== false || port.semantics !== 'read_only') fail('region read projection must be read-only with deadline semantics');
if (!manifest.includes('[fba.provider]') || !manifest.includes('registry = "contracts/region-fba-registry.json"') || !manifest.includes(`contract_id = "${contractId}"`) || /^[ 	]*contract_version\s*=/m.test(manifest) || !manifest.includes('context = "rustok_api::ports::PortContext"') || !manifest.includes('error = "rustok_api::ports::PortError"')) fail('manifest metadata drift');
{
  // The registry names the ports consumers import; the crate root has to publish exactly those,
  // whichever re-export shape it uses (the wildcard is accepted, explicit lists are preferred).
  const surface = requirePortSurface(lib, registry);
  if (!surface.ok) fail(surface.message);
}
for (const marker of ['trait RegionReadPort', 'RegionReadRequest', 'RegionListRequest', 'RegionReadProjection', 'trait RegionTaxPolicyReadPort', 'RegionTaxPolicyProjection', 'RegionCurrencyTransactionRead', 'RegionCurrencyProjection', 'use rustok_api::{PortContext, PortError};', 'Serialize, Deserialize']) {
  if (!contract.includes(marker)) fail(`port contract missing ${marker}`);
}
for (const marker of ['impl RegionReadPort for crate::RegionService', 'require_region_read_policy(', '.require_policy(PortCallPolicy::read())', 'region.country_code_empty', 'region.tenant_id_invalid', 'read_region_tax_policy_projection_in_tx', 'read_region_currency_projection_in_tx', 'impl rustok_region_ports::RegionTaxPolicyReadPort for crate::RegionService']) {
  if (!ports.includes(marker)) fail(`in-process port adapter missing ${marker}`);
}
if (!ports.includes('use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};')) fail('region port must import shared rustok-api primitives');
if (ports.includes('require_write_semantics()?')) fail('region read port must not require write idempotency');
if (!plan.includes('- FBA status: `boundary_ready`') || !plan.includes(registryPath) || !plan.includes('RegionReadPort') || !plan.includes('region-contract-test-static-matrix.json') || !plan.includes(registry.evidence.runtime_order_smoke)) fail('local plan FBA evidence drift');
if (!central.includes('| `region` |') || !central.includes(registryPath) || !central.includes(registry.evidence.runtime_order_smoke) || !central.includes('| `region` | admin + storefront | `in_progress` | `boundary_ready`')) fail('central readiness board drift');
if (evidence.schema_version !== 1 || evidence.module !== 'region' || evidence.status !== 'static_matrix_locked') fail('evidence identity drift');
if (evidence.generated_from !== registryPath || evidence.runner !== 'scripts/verify/verify-region-fba.mjs' || evidence.contract_id !== contractId || Object.hasOwn(evidence, 'contract_version')) fail('evidence source/runner/contract identity drift');
if (!sameSet(evidence.profiles, registry.contract_tests.profiles)) fail('evidence profile drift');
for (const op of ['read_region', 'list_regions_for_tenant', 'read_tax_policy', 'read_region_currency']) {
  const registryCase = registry.contract_tests.cases.find((entry) => entry.operation === op);
  const evidenceCase = evidence.cases.find((entry) => entry.operation === op);
  if (!registryCase || !evidenceCase || evidenceCase.execution_status !== 'static_locked_runtime_pending' || !sameSet(evidenceCase.assertions, registryCase.assertions)) fail(`${op} evidence case drift`);
}
if (!sameSet(evidence.fallback_smoke.profiles, registry.contract_tests.fallback_smoke.profiles)) fail('fallback profile drift');
if (runtimeOrderSmoke.generated_from !== registryPath || runtimeOrderSmoke.runner !== registry.evidence.runtime_order_smoke_runner || runtimeOrderSmoke.status !== 'executable_no_compile' || runtimeOrderSmoke.contract_id !== contractId || Object.hasOwn(runtimeOrderSmoke, 'contract_version')) fail('runtime order smoke header drift');
if (!sameSet(runtimeOrderSmoke.fallback_profiles, registry.fallback_profiles)) fail('runtime order fallback profile drift');
const registryModes = [...new Set(registry.consumers.flatMap((consumer) => consumer.degraded_modes ?? []))];
if (!sameSet(runtimeOrderSmoke.degraded_modes, registryModes)) fail('runtime order degraded mode drift');
for (const smokeCase of runtimeOrderSmoke.cases) {
  for (const marker of smokeCase.source_order) {
    if (!ports.includes(marker)) fail(`${smokeCase.operation} runtime order source marker missing ${marker}`);
  }
}
const taxPolicyBody = ports.split('async fn read_tax_policy(')[1]?.split('struct RegionReadContextFacts')[0] ?? '';
const taxOrder = ['require_region_read_policy(&context, operation)?', 'parse_tenant_id(&context, operation)?', 'self.begin_projection_read()', 'read_region_tax_policy_projection_in_tx(&tx', 'tx.commit()'];
let prior = -1;
for (const marker of taxOrder) { const next = taxPolicyBody.indexOf(marker); if (next <= prior) fail(`tax policy admission or snapshot order drift at ${marker}`); prior = next; }
const currencyPort = registry.ports.find((entry) => entry.name === 'RegionCurrencyTransactionRead');
if (!currencyPort || currencyPort.owner !== 'region' || !sameSet(currencyPort.operations, ['read_region_currency']) || currencyPort.semantics !== 'read_only' || !currencyPort.deadline_required || currencyPort.idempotency_required) fail('Region currency transaction contract drift');
const currencyBody = ports.split('pub fn read_region_currency_projection_in_tx')[1]?.split('/// Native future borrowing')[0] ?? '';
const currencyOrder = ['require_region_read_policy(&context, operation)?', 'parse_tenant_id(&context, operation)?', 'if region_id.is_nil()', 'RegionService::read_currency_in_tx(tx, tenant_id, region_id)', 'RegionCurrencyProjection'];
prior = -1;
for (const marker of currencyOrder) { const next = currencyBody.indexOf(marker); if (next <= prior) fail(`currency projection scope or snapshot order drift at ${marker}`); prior = next; }
for (const forbidden of ['.begin(', '.commit(', '.rollback(']) if (currencyBody.includes(forbidden)) fail(`currency callback finishes or replaces the caller snapshot: ${forbidden}`);
console.log('[verify-region-fba] Region FBA provider metadata, port semantics and static evidence are consistent');
