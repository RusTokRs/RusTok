import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { currentEcommerceContractId, matchesEcommerceProviderContract } from './lib/ecommerce-fba-contract.mjs';

const defaultRoot = new URL('../../', import.meta.url);

export class TaxFbaVerificationError extends Error {
  constructor(message) {
    super(message);
    this.name = 'TaxFbaVerificationError';
  }
}

const read = (root, path) => readFileSync(new URL(path, root), 'utf8');
const readJson = (root, path) => JSON.parse(read(root, path));
const fail = (message) => {
  throw new TaxFbaVerificationError(message);
};
const sameSet = (actual, expected) =>
  Array.isArray(actual) &&
  Array.isArray(expected) &&
  actual.length === expected.length &&
  expected.every((item) => actual.includes(item));

export function verifyTaxFba({ root = defaultRoot } = {}) {
  const registryPath = 'crates/modules/rustok-tax/contracts/tax-fba-registry.json';
  const evidencePath = 'crates/modules/rustok-tax/contracts/evidence/tax-contract-test-static-matrix.json';
  const registry = readJson(root, registryPath);
  const evidence = readJson(root, evidencePath);
  const runtimeSmoke = readJson(root, registry.evidence.runtime_contract_smoke);
  const manifest = read(root, 'crates/modules/rustok-tax/rustok-module.toml');
  const plan = read(root, 'crates/modules/rustok-tax/docs/implementation-plan.md');
  const central = read(root, 'docs/modules/registry.md');
  const cargo = read(root, 'crates/modules/rustok-tax/Cargo.toml');
  const libSource = read(root, 'crates/modules/rustok-tax/src/lib.rs');
  const contextSource = read(root, 'crates/modules/rustok-tax/src/ports/in_process.rs');
  const portSource = read(root, 'crates/modules/rustok-tax/src/ports/calculation.rs');
  const servicesSource = read(root, 'crates/modules/rustok-tax/src/services/calculation.rs');
  const dtoSource = read(root, 'crates/modules/rustok-tax/ports/src/lib.rs');

  if (registry.schema_version !== 1) fail('tax registry schema_version must be 1');
  if (registry.module !== 'tax') fail('tax registry module drift');
  if (registry.role !== 'provider') fail('tax registry role must be provider');
  if (!['in_progress', 'boundary_ready'].includes(registry.status)) fail('tax registry status must be boundary_ready');
  if (!matchesEcommerceProviderContract('tax', registry)) fail('tax contract identity drift');
  if (!Array.isArray(registry.ports) || registry.ports.length !== 1) fail('tax registry must expose one port');

  const [port] = registry.ports;
  if (port.name !== 'TaxCalculationPort') fail('tax port name drift');
  if (!port.operations.includes('calculate_tax')) fail('tax port lacks calculate_tax operation');
  if (port.context !== 'rustok_api::ports::PortContext') fail('tax port context drift');
  if (port.error !== 'rustok_api::ports::PortError') fail('tax port error drift');
  if (port.deadline_required !== true) fail('tax port must require deadline semantics');
  if (port.idempotency_required !== false) fail('tax calculation remains read-like and must not require write idempotency semantics');

  if (!manifest.includes('[fba.provider]')) fail('tax manifest lacks provider metadata');
  if (!manifest.includes('registry = "contracts/tax-fba-registry.json"')) fail('tax manifest registry drift');
  const provider = manifest.split('[fba.provider]')[1]?.split(/^\[/m)[0] ?? '';
  const identities = [...provider.matchAll(/^[ \t]*contract_id\s*=\s*"([^"]+)"[ \t]*(?:#[^\n]*)?$/gm)];
  if (identities.length !== 1 || identities[0][1] !== currentEcommerceContractId('tax') ||
      /^[ \t]*contract_version\s*=/m.test(provider)) fail('tax manifest contract identity drift');
  if (!cargo.includes('rustok-api.workspace = true')) fail('tax Cargo.toml lacks rustok-api dependency');
  if (!libSource.includes('pub mod ports;') || !libSource.includes('pub use ports::TaxCalculationPort;')) {
    fail('tax lib.rs must export the port module and root trait contract');
  }
  if (!libSource.includes('pub use ports::in_process::{') || !libSource.includes('in_process_tax_calculation_port')) {
    fail('tax lib.rs must export canonical context-preserving construction');
  }
  if (!contextSource.includes('impl TaxCalculationPort for InProcessTaxCalculationPort')) {
    fail('tax canonical in-process wrapper must implement TaxCalculationPort');
  }
  if (!contextSource.includes('self.inner.calculate_tax(context, request).await')) {
    fail('tax canonical wrapper must delegate through the owner port');
  }
  if (!dtoSource.includes('trait TaxCalculationPort')) fail('portable tax port source lacks trait');
  if (!dtoSource.includes('pub fn validate_calculation_request(') || !portSource.includes('rustok_tax_ports::validate_calculation_request(')) fail('shared tax request invariant drift');
  if (!dtoSource.includes('pub fn validate_calculation_result(') || !portSource.includes('rustok_tax_ports::validate_calculation_result(')) fail('shared tax result invariant drift');
  if (!portSource.includes('impl TaxCalculationPort for crate::TaxService')) fail('tax port source lacks in-process TaxService impl');
  if (!portSource.includes('require_tax_calculation_policy(&context, owner_operation)?;')) {
    fail('tax calculate_tax must enforce shared read/deadline semantics');
  }
  if (portSource.includes('require_write_semantics()?')) fail('tax calculate_tax must not require write idempotency semantics');
  if (!/PortError::validation\(\s*"tax\.validation"/.test(portSource)) fail('tax errors must map to typed PortError validation');
  if (!dtoSource.includes('Serialize, Deserialize')) fail('tax service DTOs must be serializable for transport-neutral ports');

  if (!plan.includes('- FBA status: `boundary_ready`')) fail('tax local plan FBA status drift');
  if (!plan.includes(registryPath)) fail('tax local plan lacks registry evidence');
  if (!plan.includes(registry.evidence.runtime_contract_smoke)) fail('tax local plan lacks runtime smoke evidence');
  if (!central.includes('| `tax` |') || !central.includes(registryPath)) fail('central readiness board lacks tax FBA evidence');
  if (!central.includes(registry.evidence.runtime_contract_smoke)) fail('central readiness board lacks tax runtime smoke evidence');

  if (evidence.schema_version !== 1) fail('tax evidence schema_version must be 1');
  if (evidence.module !== 'tax') fail('tax evidence module drift');
  if (evidence.status !== 'static_matrix_locked') fail('tax evidence status drift');
  if (evidence.generated_from !== registryPath) fail('tax evidence source drift');
  if (evidence.runner !== 'scripts/verify/verify-tax-fba.mjs') fail('tax evidence runner drift');
  if (!matchesEcommerceProviderContract('tax', registry, evidence)) fail('tax evidence contract identity drift');
  if (!sameSet(evidence.profiles, registry.contract_tests.profiles)) fail('tax evidence profile drift');
  const registryCase = registry.contract_tests.cases.find((entry) => entry.operation === 'calculate_tax');
  const evidenceCase = evidence.cases.find((entry) => entry.operation === 'calculate_tax');
  if (!registryCase || !evidenceCase) fail('tax calculate_tax contract case missing');
  if (evidenceCase.execution_status !== 'static_locked_runtime_pending') fail('tax evidence execution status drift');
  if (!sameSet(evidenceCase.assertions, registryCase.assertions)) fail('tax evidence assertion drift');
  if (!sameSet(evidence.fallback_smoke.profiles, registry.contract_tests.fallback_smoke.profiles)) {
    fail('tax fallback evidence profile drift');
  }

  if (runtimeSmoke.generated_from !== registryPath) fail('tax runtime smoke source drift');
  if (runtimeSmoke.runner !== registry.evidence.runtime_contract_smoke_runner) fail('tax runtime smoke runner drift');
  if (runtimeSmoke.status !== 'executable_no_compile') fail('tax runtime smoke status drift');
  if (!matchesEcommerceProviderContract('tax', registry, runtimeSmoke)) fail('tax runtime smoke contract identity drift');
  if (!sameSet(runtimeSmoke.fallback_profiles, registry.contract_tests.fallback_smoke.profiles)) {
    fail('tax runtime smoke fallback profile drift');
  }
  if (!sameSet(runtimeSmoke.degraded_modes, registry.contract_tests.fallback_smoke.degraded_modes)) {
    fail('tax runtime smoke degraded mode drift');
  }
  const runtimeCase = runtimeSmoke.cases.find((entry) => entry.operation === 'calculate_tax');
  if (!runtimeCase) fail('tax runtime smoke calculate_tax case missing');
  for (const marker of runtimeCase.source_order) {
    if (!portSource.includes(marker) && !servicesSource.includes(marker)) {
      fail(`tax runtime source missing ${marker}`);
    }
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    verifyTaxFba();
    console.log('tax FBA registry and static contract evidence verified');
  } catch (error) {
    if (error instanceof TaxFbaVerificationError) {
      console.error(`tax FBA verification failed: ${error.message}`);
      process.exit(1);
    }
    throw error;
  }
}
