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
const ports = read(registry.in_process_provider_impl.declaration_source);
const implementation = read(registry.in_process_provider_impl.source);
const historicalContract = read('crates/modules/rustok-outbox/ports/src/historical_route.rs');
const historicalNative = read('crates/modules/rustok-outbox/src/historical_route.rs');
const historicalWorker = read('crates/modules/rustok-events-module/src/iggy_module_delivery_worker.rs');
const historicalPreparation = read('crates/modules/rustok-events-module/src/runtime_preparation.rs');
for (const marker of ['pub trait OutboxHistoricalFactory', 'pub trait OutboxHistoricalRoutePort', 'pub trait OutboxHistoricalCursorPort', 'server-iggy-fanout:', 'server-iggy-broker:']) {
  if (!historicalContract.includes(marker)) fail('historical route contract missing ' + marker);
}
for (const marker of ['OutboxRelay::new_broker_only(db.clone(), target.clone())', 'IggyCutover::new(&self.db, &self.identity.source, &self.target, group)', 'IggyModuleDelivery::open_with_delivery(']) {
  if (!historicalNative.includes(marker)) fail('historical owner missing ' + marker);
}
for (const marker of ['selected.scope != scope', 'selected.cursor.shutdown().await', 'delivery.open(&scope).await']) {
  if (!historicalWorker.includes(marker)) fail('selected historical cursor missing ' + marker);
}
for (const marker of ['historical_factory.historical_route(', 'selected.validate(&identity, &request.relay_admission.policy)?;', 'compensate(configuration(error), crate::close_iggy_transport(&broker))']) {
  if (!historicalPreparation.includes(marker)) fail('selected historical preparation missing ' + marker);
}
const relayAdmission = read('crates/modules/rustok-outbox/ports/src/relay_admission.rs');
const runtimeFactory = read('crates/modules/rustok-outbox/ports/src/runtime_factory.rs');
const drainStorage = read('crates/libs/rustok-outbox-storage/src/drain.rs');
if (!runtimeFactory.includes('pub trait OutboxRuntimeFactory') || !runtimeFactory.includes('LOCAL_OUTBOX_ROUTE: &str = "server-local"') || !runtimeFactory.includes('self.route != LOCAL_OUTBOX_ROUTE || &self.policy != policy')) fail('local relay factory must verify the admitted identity and policy');
if (!drainStorage.includes('verify_standalone_drain_in_tx(txn).await?;') || !drainStorage.includes('LOCK TABLE outbox_iggy_cutovers IN SHARE MODE NOWAIT') || !drainStorage.includes('crate::OutboxConsumer::verify_local_resume(txn).await')) fail('borrowed resume must retain queue and historical route fences');
const preparation = read('crates/modules/rustok-events-module/src/runtime_preparation.rs');
const profileControl = read('crates/modules/rustok-events-module/src/profile_control.rs');
const eventRuntime = read('crates/modules/rustok-events-module/src/event_runtime.rs');
const hostFactory = read('apps/server/src/services/event_transport_factory.rs');
if (!relayAdmission.includes('pub trait OutboxRelayAdmissionPort') || !relayAdmission.includes('type Transaction: Sync') || !relayAdmission.includes('evidence.validate(&self.policy)?')) fail('relay admission must bind selected borrowed transaction evidence');
if (!implementation.includes('impl rustok_outbox_ports::OutboxRelayAdmissionPort for OutboxRelayAdmission') || !implementation.includes('policy.verify_execution_admission_in_tx(txn)')) fail('relay admission owner implementation missing');
if (!/request\s*\.relay_admission\s*\.admit_in_tx\(&txn, &relay_admission_context\(\)\)/.test(preparation) || !preparation.includes('txn.rollback().await') || !preparation.includes('txn.commit().await')) fail('startup owns selected transaction and settlement');
if (!profileControl.includes('.admit_in_tx(&txn, &crate::runtime_preparation::relay_admission_context())') || !eventRuntime.includes('.admit_in_tx(txn, &crate::runtime_preparation::relay_admission_context())')) fail('profile and offline retirement must borrow the selected admission');
if (!hostFactory.includes('historical_factory: Some(Arc::new(rustok_outbox::NativeOutboxHistoricalFactory))')) fail('host must select actual historical owner');
if (!hostFactory.includes('outbox_factory: Some(Arc::new(rustok_outbox::NativeOutboxRuntimeFactory))')) fail('host must select the actual Outbox runtime factory');
if (!implementation.includes('impl rustok_outbox_ports::OutboxRuntimeFactory for NativeOutboxRuntimeFactory')) fail('native factory missing');
if (!hostFactory.includes('Some(Arc::new(rustok_outbox::OutboxRelayAdmission))')) fail('host must select the actual native admission owner');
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
for (const marker of ['trait OutboxRelayPort', 'trait OutboxRelayRuntimePort', 'SharedOutboxRelayRuntimePort', 'PortCallPolicy::write()', 'OutboxRelayRunOnceProjection', 'PortErrorKind::Validation', 'outbox.idempotency_required']) {
  if (!ports.includes(marker)) fail(`ports marker missing ${marker}`);
}
for (const marker of ['impl OutboxRelayPort for crate::OutboxRelay', 'require_outbox_relay_policy(&context)?', 'report.validate(&request)?', 'impl OutboxRelayRuntimePort for crate::OutboxRelay']) {
  if (!implementation.includes(marker)) fail(`native provider marker missing ${marker}`);
}
if (!JSON.stringify(registry).includes('relay_metrics_projection_preserved')) fail('registry missing relay metrics assertion');
if (!ports.includes('Serialize, Deserialize')) fail('FBA DTOs must be serializable');
const [consumer] = registry.consumers ?? [];
if (!consumer || consumer.consumer_source !== 'crates/modules/rustok-events-module/src/outbox_relay_worker.rs' || consumer.consumer_operation !== 'OutboxRelayPort::process_pending_once') fail('relay worker consumer metadata drift');
const worker = /^pub fn spawn_outbox_relay_worker\([\s\S]*?^}/m.exec(relayWorker)?.[0];
const workerContext = /^fn outbox_relay_worker_context\([\s\S]*?^}/m.exec(relayWorker)?.[0];
if (!worker || !workerContext) fail('relay worker or its PortContext builder is missing');
for (const marker of ['OutboxRelayPort::process_pending_once(', 'outbox_relay_worker_context()', 'OutboxRelayRunOnceRequest {', 'report.validate(&request)', 'relay.as_ref()']) {
  if (!worker.includes(marker)) fail(`relay worker typed consumer marker missing ${marker}`);
}
for (const marker of ['.with_idempotency_key(', '.with_deadline(']) {
  if (!workerContext.includes(marker)) fail(`relay worker PortContext marker missing ${marker}`);
}
if (!relayWorker.includes('pub relay: SharedOutboxRelayRuntimePort') || /use rustok_outbox::OutboxRelay/.test(relayWorker)) fail('worker must use selected portable runtime, not native relay');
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
    if (!implementation.includes(marker)) fail(`${smokeCase.operation} runtime order source marker missing ${marker}`);
  }
}
const dlqGuard = spawnSync(process.execPath, [dlqGuardPath], { encoding: 'utf8' });
if (dlqGuard.status !== 0) fail(`DLQ tenant/RBAC guard failed: ${dlqGuard.stderr || dlqGuard.stdout}`);
console.log('[verify-outbox-fba] Outbox FBA provider metadata, port semantics, tenant-scoped DLQ administration and static evidence are consistent');
