import { readFileSync } from 'node:fs';
import { validateProviderRegistryBaseline } from './lib/fba-registry-validation.mjs';
import { reExportedNames, requirePortSurface, rustPublicSymbols } from './lib/rust-public-surface.mjs';

const root = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const json = (path) => JSON.parse(read(path));
const fail = (message) => { console.error(`[verify-rbac-fba] ${message}`); process.exit(1); };
const sameSet = (actual, expected) => Array.isArray(actual) && Array.isArray(expected) && actual.length === expected.length && expected.every((item) => actual.includes(item));

const registryPath = 'crates/modules/rustok-rbac/contracts/rbac-fba-registry.json';
const evidencePath = 'crates/modules/rustok-rbac/contracts/evidence/rbac-contract-test-static-matrix.json';
const registry = json(registryPath);
const evidence = json(evidencePath);
const runtimeSmoke = json(registry.evidence.runtime_order_smoke);
const manifest = read('crates/modules/rustok-rbac/rustok-module.toml');
const plan = read('crates/modules/rustok-rbac/docs/implementation-plan.md');
const central = read('docs/modules/registry.md');
const cargo = read('crates/modules/rustok-rbac/Cargo.toml');
const lib = read('crates/modules/rustok-rbac/src/lib.rs');
const ports = read('crates/modules/rustok-rbac/src/ports.rs');
const contract = read('crates/modules/rustok-rbac/ports/src/lib.rs');
const contractCargo = read('crates/modules/rustok-rbac/ports/Cargo.toml');

try {
  validateProviderRegistryBaseline({
    registry,
    expectedModule: 'rbac',
    expectedContractId: 'rbac.permission_decision',
    allowedStatuses: ['in_progress', 'boundary_ready'],
  });
} catch (error) {
  fail(error.message);
}
const [port] = registry.ports ?? [];
if (!port || port.name !== 'RbacPermissionDecisionPort') fail('RbacPermissionDecisionPort missing');
if (!port.operations.includes('check_permissions')) fail('port lacks check_permissions');
if (port.deadline_required !== true || port.idempotency_required !== false) fail('permission decision must be read-like with deadline semantics');
if (!manifest.includes('[fba.provider]') || !manifest.includes('registry = "contracts/rbac-fba-registry.json"') || !manifest.includes('contract_id = "rbac.permission_decision"') || /^[ 	]*contract_version\s*=/m.test(manifest)) fail('manifest metadata drift');
if (!cargo.includes('rustok-api.workspace = true')) fail('Cargo.toml must depend on rustok-api');
{
  // The registry names the ports consumers import; the crate root has to publish exactly those,
  // whichever re-export shape it uses (the wildcard is accepted, explicit lists are preferred).
  const surface = requirePortSurface(lib, registry);
  if (!surface.ok) fail(surface.message);
  const exported = reExportedNames(ports, 'rustok_rbac_ports').names;
  const symbols = new Set(rustPublicSymbols(contract).map(({ name }) => name));
  for (const name of [port.name, 'RbacPermissionCheckMode', 'RbacPermissionCheckRequest', 'RbacPermissionCheckResponse']) {
    if (!symbols.has(name) || !exported.includes(name)) fail(`owner port must define and re-export ${name}`);
  }
}
for (const marker of ['struct RbacPermissionDecisionProvider', 'impl<R> RbacPermissionDecisionPort for RbacPermissionDecisionProvider<R>', 'context.require_policy(PortCallPolicy::read())?', 'parse_tenant_id(&context)?', 'parse_user_actor(&context)?', '.resolve_permissions(&tenant_id, &user_id)', 'RbacPermissionCheckRequest', 'RbacPermissionCheckResponse', 'rbac.permissions_empty', 'PortErrorKind::Validation']) {
  if (!ports.includes(marker)) fail(`ports source missing ${marker}`);
}
if (ports.includes('require_write_semantics()?')) fail('RBAC decision port must not require write idempotency');
if (!contract.includes('Serialize, Deserialize')) fail('RBAC FBA DTOs must be serializable');
if (!cargo.includes('rustok-rbac-ports.workspace = true')) fail('RBAC provider must depend on its contract');
const contractDependencies = contractCargo.split('[dependencies]')[1]?.split(/\n\[/)[0] ?? '';
if (/^\s*(?:rustok-rbac|sea-orm(?:-migration)?)[.\s=]/m.test(contractDependencies)) fail('RBAC port must not depend on engine or SeaORM');
if (!contractDependencies.includes('rustok-core = { workspace = true, optional = true }') ||
    !contractCargo.includes('embedded = ["dep:rustok-core"]') ||
    !contractCargo.includes('default = []')) fail('only embedded authoring may depend on Core');
if (!plan.includes('- FBA status: `boundary_ready`') || !plan.includes(registryPath) || !plan.includes('RbacPermissionDecisionPort') || !plan.includes('rbac-contract-test-static-matrix.json') || !plan.includes(registry.evidence.runtime_order_smoke)) fail('local plan FBA evidence drift');
if (!central.includes('| `rbac` |') || !central.includes(registryPath) || !central.includes(registry.evidence.runtime_order_smoke) || !central.includes('`in_progress` | `boundary_ready`')) fail('central readiness board drift');
if (evidence.schema_version !== 1 || evidence.module !== 'rbac' || evidence.status !== 'static_matrix_locked') fail('evidence identity drift');
if (evidence.generated_from !== registryPath || evidence.runner !== 'scripts/verify/verify-rbac-fba.mjs' || evidence.contract_id !== registry.contract_id || Object.hasOwn(evidence, 'contract_version')) fail('evidence source/runner/contract identity drift');
if (!sameSet(evidence.profiles, registry.contract_tests.profiles)) fail('evidence profile drift');
const registryCase = registry.contract_tests.cases.find((entry) => entry.operation === 'check_permissions');
const evidenceCase = evidence.cases.find((entry) => entry.operation === 'check_permissions');
if (!registryCase || !evidenceCase || evidenceCase.execution_status !== 'static_locked_runtime_pending' || !sameSet(evidenceCase.assertions, registryCase.assertions)) fail('check_permissions evidence case drift');
if (!sameSet(evidence.fallback_smoke.profiles, registry.contract_tests.fallback_smoke.profiles)) fail('fallback profile drift');
if (runtimeSmoke.generated_from !== registryPath || runtimeSmoke.runner !== registry.evidence.runtime_order_smoke_runner || runtimeSmoke.status !== 'executable_no_compile' || runtimeSmoke.contract_id !== registry.contract_id || Object.hasOwn(runtimeSmoke, 'contract_version')) fail('runtime order smoke header drift');
if (!sameSet(runtimeSmoke.fallback_profiles, registry.contract_tests.fallback_smoke.profiles)) fail('runtime order fallback profile drift');
if (!sameSet(runtimeSmoke.degraded_modes, registry.contract_tests.fallback_smoke.degraded_modes)) fail('runtime order degraded mode drift');
const runtimeCase = runtimeSmoke.cases.find((entry) => entry.operation === 'check_permissions');
if (!runtimeCase) fail('runtime order case missing check_permissions');
for (const marker of runtimeCase.source_order) {
  if (!ports.includes(marker)) fail(`runtime order source marker missing ${marker}`);
}
console.log('[verify-rbac-fba] RBAC FBA provider metadata, port semantics and static evidence are consistent');
