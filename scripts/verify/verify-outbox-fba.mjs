import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { validateProviderRegistryBaseline } from './lib/fba-registry-validation.mjs';
import { requirePortSurface } from './lib/rust-public-surface.mjs';
const root = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const json = (path) => JSON.parse(read(path));
const fail = (message) => { console.error(`[verify-outbox-fba] ${message}`); process.exit(1); };
const sameSet = (actual, expected) => Array.isArray(actual) && Array.isArray(expected) && actual.length === expected.length && expected.every((item) => actual.includes(item));
const registryPath = 'crates/modules/rustok-outbox/contracts/outbox-fba-registry.json';
const evidencePath = 'crates/modules/rustok-outbox/contracts/evidence/outbox-contract-test-static-matrix.json';
const dlqGuardPath = 'scripts/verify/verify-outbox-dlq-tenant-rbac.mjs';
const registry = json(registryPath);
const evidence = json(evidencePath);
const runtimeOrderSmoke = json(registry.evidence.runtime_order_smoke);
const manifest = read('crates/modules/rustok-outbox/rustok-module.toml');
const plan = read('crates/modules/rustok-outbox/docs/implementation-plan.md');
const central = read('docs/modules/registry.md');
const pkg = json('package.json');
const lib = read('crates/modules/rustok-outbox/src/lib.rs');
const ports = read('crates/modules/rustok-outbox/src/ports.rs');
const relayWorker = read('crates/modules/rustok-events-module/src/outbox_relay_worker.rs');
if (pkg.scripts?.['verify:outbox:fba'] !== 'node scripts/verify/verify-outbox-fba.mjs && npm run verify:owner:fba-runtime-order') fail('package script verify:outbox:fba drift');
const contractId = 'outbox.relay_control';
try {
  validateProviderRegistryBaseline({
    registry,
    expectedModule: 'outbox',
    expectedContractId: contractId,
    allowedStatuses: ['in_progress', 'boundary_ready'],
  });
} catch (error) {
  fail(error.message);
}
const [port] = registry.ports ?? [];
if (!port || port.name !== 'OutboxRelayPort' || !port.operations.includes('process_pending_once')) fail('OutboxRelayPort operation missing');
if (port.context !== 'rustok_api::ports::PortContext' || port.error !== 'rustok_api::ports::PortError') fail('context/error drift');
if (port.deadline_required !== true || port.idempotency_required !== true) fail('relay control must keep deadline + write idempotency semantics');
if (!manifest.includes('[fba.provider]') || !manifest.includes('registry = "contracts/outbox-fba-registry.json"') || !manifest.includes(`contract_id = "${contractId}"`) || /^[ 	]*contract_version\s*=/m.test(manifest) || !manifest.includes('context = "rustok_api::ports::PortContext"') || !manifest.includes('error = "rustok_api::ports::PortError"')) fail('manifest FBA provider drift');
{
  // The registry names the ports consumers import; the crate root has to publish exactly those,
  // whichever re-export shape it uses (the wildcard is accepted, explicit lists are preferred).
  const surface = requirePortSurface(lib, registry);
  if (!surface.ok) fail(surface.message);
}
for (const marker of ['trait OutboxRelayPort', 'impl OutboxRelayPort for crate::OutboxRelay', 'require_outbox_relay_policy(&context)?', 'PortCallPolicy::write()', 'OutboxRelayRunOnceProjection', 'PortErrorKind::Validation', 'outbox.idempotency_required']) {
  if (!ports.includes(marker)) fail(`ports marker missing ${marker}`);
}
if (!JSON.stringify(registry).includes('relay_metrics_projection_preserved')) fail('registry missing relay metrics assertion');
if (!ports.includes('Serialize, Deserialize')) fail('FBA DTOs must be serializable');
const [consumer] = registry.consumers ?? [];
if (!consumer || consumer.consumer_source !== 'crates/modules/rustok-events-module/src/outbox_relay_worker.rs' || consumer.consumer_operation !== 'OutboxRelayPort::process_pending_once') fail('relay worker consumer metadata drift');
const worker = /^pub fn spawn_outbox_relay_worker\([\s\S]*?^}/m.exec(relayWorker)?.[0];
const workerContext = /^fn outbox_relay_worker_context\([\s\S]*?^}/m.exec(relayWorker)?.[0];
if (!worker || !workerContext) fail('relay worker or its PortContext builder is missing');
for (const marker of ['OutboxRelayPort::process_pending_once(', 'outbox_relay_worker_context()', 'OutboxRelayRunOnceRequest {']) {
  if (!worker.includes(marker)) fail(`relay worker typed consumer marker missing ${marker}`);
}
for (const marker of ['.with_idempotency_key(', '.with_deadline(']) {
  if (!workerContext.includes(marker)) fail(`relay worker PortContext marker missing ${marker}`);
}
if (/(?:\.|OutboxRelay::)process_pending_once\s*\(/.test(worker)) fail('relay worker bypasses OutboxRelayPort');
if (!plan.includes('- FBA status: `boundary_ready`') || !plan.includes(registryPath) || !plan.includes('OutboxRelayPort') || !plan.includes('outbox-contract-test-static-matrix.json') || !plan.includes(registry.evidence.runtime_order_smoke)) fail('local plan FBA evidence drift');
const outboxReadinessRow = central.split('\n').find((line) => /^\|\s*`outbox`\s*\|/.test(line));
const [, , , outboxUiStatus, outboxFbaStatus] = (outboxReadinessRow ?? '').split('|').map((cell) => cell.trim());
if (
  outboxUiStatus !== '`in_progress`' ||
  outboxFbaStatus !== '`boundary_ready`' ||
  !outboxReadinessRow.includes(registryPath) ||
  !outboxReadinessRow.includes(registry.evidence.runtime_order_smoke)
) fail('central readiness board drift');
if (evidence.schema_version !== 1 || evidence.module !== 'outbox' || evidence.status !== 'static_matrix_locked') fail('evidence identity drift');
if (evidence.generated_from !== registryPath || evidence.runner !== 'scripts/verify/verify-outbox-fba.mjs' || evidence.contract_id !== contractId || Object.hasOwn(evidence, 'contract_version')) fail('evidence source/runner/contract identity drift');
if (!sameSet(evidence.profiles, registry.contract_tests.profiles)) fail('evidence profile drift');
if (evidence.consumer_composition?.status !== 'static_port_invocation_checked' || evidence.consumer_composition.source !== consumer.consumer_source || evidence.consumer_composition.operation !== consumer.consumer_operation || !sameSet(evidence.consumer_composition.assertions, ['typed_port_invocation', 'deadline_preserved', 'idempotency_preserved'])) fail('consumer composition evidence drift');
const rc = registry.contract_tests.cases.find((entry) => entry.operation === 'process_pending_once');
const ec = evidence.cases.find((entry) => entry.operation === 'process_pending_once');
if (!rc || !ec || ec.execution_status !== 'runtime_cases_planned_uncompiled' || !sameSet(ec.assertions, rc.assertions)) fail('process_pending_once evidence case drift');
if (!sameSet(evidence.fallback_smoke.profiles, registry.contract_tests.fallback_smoke.profiles)) fail('fallback profile drift');
if (runtimeOrderSmoke.generated_from !== registryPath || runtimeOrderSmoke.runner !== registry.evidence.runtime_order_smoke_runner || runtimeOrderSmoke.status !== 'executable_no_compile' || runtimeOrderSmoke.contract_id !== contractId || Object.hasOwn(runtimeOrderSmoke, 'contract_version')) fail('runtime order smoke header drift');
if (!sameSet(runtimeOrderSmoke.fallback_profiles, registry.contract_tests.fallback_smoke.profiles)) fail('runtime order fallback profile drift');
if (!sameSet(runtimeOrderSmoke.degraded_modes, registry.contract_tests.fallback_smoke.degraded_modes)) fail('runtime order degraded mode drift');
for (const smokeCase of runtimeOrderSmoke.cases) {
  for (const marker of smokeCase.source_order) {
    if (!ports.includes(marker)) fail(`${smokeCase.operation} runtime order source marker missing ${marker}`);
  }
}
const dlqGuard = spawnSync(process.execPath, [dlqGuardPath], { encoding: 'utf8' });
if (dlqGuard.status !== 0) fail(`DLQ tenant/RBAC guard failed: ${dlqGuard.stderr || dlqGuard.stdout}`);
console.log('[verify-outbox-fba] Outbox FBA provider metadata, port semantics, tenant-scoped DLQ administration and static evidence are consistent');
