import fs from 'node:fs';
import { isCurrentCommentsThreadContract } from './lib/comments-fba-contract.mjs';
import { requirePortSurface } from './lib/rust-public-surface.mjs';

function read(path) { return fs.readFileSync(path, 'utf8'); }
function json(path) { return JSON.parse(read(path)); }
function fail(message) { console.error(`[verify-comments-fba] ${message}`); process.exit(1); }
function hasAll(text, snippets, label) { for (const s of snippets) if (!text.includes(s)) fail(`${label} missing ${s}`); }
function hasNone(text, snippets, label) { for (const s of snippets) if (text.includes(s)) fail(`${label} contains forbidden ${s}`); }
function sameList(actual, expected) { return JSON.stringify(actual) === JSON.stringify(expected); }
function sameSet(actual, expected) { return [...actual].sort().join('|') === [...expected].sort().join('|'); }

const registryPath = 'crates/modules/rustok-comments/contracts/comments-fba-registry.json';
const evidencePath = 'crates/modules/rustok-comments/contracts/evidence/comments-contract-test-static-matrix.json';
const portBoundaryVerifierPath = 'scripts/verify/verify-comments-port-boundary.mjs';
const portBoundarySelfTestPath = 'scripts/verify/verify-comments-port-boundary.test.mjs';
const threadWriteEvidencePath = 'crates/modules/rustok-comments/contracts/evidence/comments-thread-write-invariants.json';
const threadWriteVerifierPath = 'scripts/verify/verify-comments-thread-write-invariants.mjs';
const threadWriteSelfTestPath = 'scripts/verify/verify-comments-thread-write-invariants.test.mjs';
const entitiesModulePath = 'crates/modules/rustok-comments/src/entities/mod.rs';
const storageTestPath = 'crates/modules/rustok-comments/src/entities/thread_storage_tests.rs';
const initialMigrationPath = 'crates/modules/rustok-comments/src/migrations/m20260328_000001_create_comments_tables.rs';
const removedRichtextCutoverPath = 'crates/modules/rustok-comments/src/migrations/m20260723_000008_cutover_comment_richtext.rs';
const packageJsonPath = 'package.json';
const expectedOperations = [
  'create_comment',
  'get_comment',
  'list_comments_for_target',
  'list_public_comments_for_target',
  'update_comment',
  'set_comment_status',
  'set_thread_status',
  'delete_comment',
];
const expectedVerifySteps = [
  'node scripts/verify/verify-comments-fba.mjs',
  'npm run verify:comments:port-boundary',
  'npm run verify:comments:thread-write-invariants',
  'npm run verify:owner:fba-runtime-order',
];
const expectedTestSteps = [
  'npm run test:verify:comments:port-boundary',
  'npm run test:verify:comments:thread-write-invariants',
  'npm run test:verify:owner:fba-runtime-order',
];
const registry = json(registryPath);
const evidence = json(evidencePath);
const runtimeSmoke = json(registry.evidence.runtime_order_smoke);
const threadWriteEvidence = json(registry.evidence.thread_write_invariants);
const packageJson = json(packageJsonPath);

if (registry.schema_version !== 5) fail('registry schema_version drift');
if (registry.module !== 'comments' || registry.role !== 'provider' || !['in_progress', 'boundary_ready'].includes(registry.status)) fail('registry identity/status drift');
if (!isCurrentCommentsThreadContract(registry)) fail('Comments contract identity drift');
const port = registry.ports?.[0];
if (!port || port.name !== 'CommentsThreadPort') fail('port name drift');
hasAll(JSON.stringify(port), expectedOperations, 'port operations');
if (port.context !== 'rustok_api::ports::PortContext' || port.error !== 'rustok_api::ports::PortError') fail('port context/error drift');

const chain = registry.verification_chain;
if (chain?.package_script !== 'verify:comments:fba') fail('verification chain package script drift');
if (chain?.test_package_script !== 'test:verify:comments:fba') fail('verification chain test package script drift');
if (!sameList(chain?.steps ?? [], expectedVerifySteps)) fail('registry verification chain steps drift');
if (!sameList(chain?.test_steps ?? [], expectedTestSteps)) fail('registry verification chain test steps drift');
const portBoundaryGate = chain?.source_gates?.comments_port_boundary;
if (
  portBoundaryGate?.package_script !== 'verify:comments:port-boundary'
  || portBoundaryGate?.test_package_script !== 'test:verify:comments:port-boundary'
  || portBoundaryGate?.verifier !== portBoundaryVerifierPath
  || portBoundaryGate?.self_test !== portBoundarySelfTestPath
  || portBoundaryGate?.evidence !== evidencePath
) fail('comments port source gate drift');
const threadWriteGate = chain?.source_gates?.thread_write_invariants;
if (
  threadWriteGate?.package_script !== 'verify:comments:thread-write-invariants'
  || threadWriteGate?.test_package_script !== 'test:verify:comments:thread-write-invariants'
  || threadWriteGate?.verifier !== threadWriteVerifierPath
  || threadWriteGate?.self_test !== threadWriteSelfTestPath
  || threadWriteGate?.unit_test !== storageTestPath
  || threadWriteGate?.evidence !== threadWriteEvidencePath
) fail('thread write source gate drift');
if (!sameList(packageJson.scripts?.['verify:comments:fba']?.split(' && ') ?? [], expectedVerifySteps)) fail('package Comments FBA verify chain drift');
if (!sameList(packageJson.scripts?.['test:verify:comments:fba']?.split(' && ') ?? [], expectedTestSteps)) fail('package Comments FBA test chain drift');
if (packageJson.scripts?.['verify:comments:port-boundary'] !== `node ${portBoundaryVerifierPath}`) fail('comments port leaf verifier command drift');
if (packageJson.scripts?.['test:verify:comments:port-boundary'] !== `node ${portBoundarySelfTestPath}`) fail('comments port leaf self-test command drift');
if (packageJson.scripts?.['verify:comments:thread-write-invariants'] !== `node ${threadWriteVerifierPath}`) fail('thread write leaf verifier command drift');
if (packageJson.scripts?.['test:verify:comments:thread-write-invariants'] !== `node ${threadWriteSelfTestPath}`) fail('thread write leaf self-test command drift');
for (const filePath of [
  evidencePath,
  portBoundaryVerifierPath,
  portBoundarySelfTestPath,
  threadWriteEvidencePath,
  threadWriteVerifierPath,
  threadWriteSelfTestPath,
  entitiesModulePath,
  storageTestPath,
]) {
  if (!fs.existsSync(filePath)) fail(`Comments source gate file is missing ${filePath}`);
}

const manifest = read('crates/modules/rustok-comments/rustok-module.toml');
hasAll(manifest, ['[fba.provider]', 'registry = "contracts/comments-fba-registry.json"', 'contract_id = "comments.thread"'], 'manifest');
const cargo = read('crates/modules/rustok-comments/Cargo.toml');
hasAll(cargo, [
  'rustok-api.workspace = true',
  '"dep:rustok-events"',
  'rustok-events = { workspace = true, optional = true }',
  '"dep:rustok-outbox-storage"',
  'rustok-outbox-storage = { workspace = true, optional = true }',
], 'Cargo.toml');
const lib = read('crates/modules/rustok-comments/src/lib.rs');
{
  // See lib/rust-public-surface.mjs: the registry names the ports, the crate root must publish them.
  const surface = requirePortSurface(lib, registry);
  if (!surface.ok) fail(surface.message);
}
hasAll(lib, ['mod public_read;'], 'lib.rs');
const dto = read('crates/modules/rustok-comments/ports/src/dto.rs');
hasAll(dto, [
  'use rustok_api::{RichTextDocument, RichTextView};',
  'pub body: RichTextDocument',
  'pub body: Option<RichTextDocument>',
  'pub body: RichTextView',
  'pub body_text: String',
], 'comments richtext DTO');
if (dto.includes('body_format') || dto.includes('content_json')) fail('comments DTO restored a removed richtext compatibility field');
const bodyEntity = read('crates/modules/rustok-comments/src/entities/comment_body.rs');
if (bodyEntity.includes('body_format')) fail('comment body entity restored the removed format selector');
const initialMigration = read(initialMigrationPath);
hasAll(
  initialMigration,
  ['ColumnDef::new(CommentBodies::Body).text().not_null()'],
  'canonical Comments richtext storage schema',
);
hasNone(
  initialMigration,
  ['BodyFormat', 'body_format'],
  'canonical Comments richtext storage schema',
);
if (fs.existsSync(removedRichtextCutoverPath)) {
  fail(`removed Comments richtext cutover was restored: ${removedRichtextCutoverPath}`);
}
const richtext = read('crates/modules/rustok-comments/src/richtext.rs');
hasAll(richtext, [
  'RichTextProfile::Comment',
  'serialize_comment_body',
  'project_comment_body',
], 'comments richtext owner adapter');
const richtextContract = registry.richtext_contract;
if (
  richtextContract?.write !== 'rustok_api::RichTextDocument'
  || richtextContract?.read !== 'rustok_api::RichTextView'
  || richtextContract?.profile !== 'comment'
  || richtextContract?.format_selector !== false
) fail('comments richtext registry contract drift');

const ports = read('crates/modules/rustok-comments/src/ports.rs');
const providerImpl = 'impl CommentsThreadPort for InProcessCommentsThreadProvider';
const published = read('crates/modules/rustok-comments/ports/src/thread.rs');
hasAll(published, ['pub trait CommentsThreadPort', 'PortContext', 'PortError'], 'published ports');
hasNone(published, ['sea_orm', 'CommentsService', 'TransactionalEventBus'], 'published ports');
hasNone(dto, ['sea_orm', 'DeriveActiveEnum'], 'published DTO');
hasAll(ports, [providerImpl, 'PortContext', 'PortError', 'TransactionalEventBus', 'CommentsService::with_event_bus'], 'ports.rs');
const publicRead = read('crates/modules/rustok-comments/src/public_read.rs');
hasAll(publicRead, ['CommentStatus::Approved', 'DeletedAt.is_null()', 'list_public_comments_for_target'], 'public comments projection');
const services = read('crates/modules/rustok-comments/src/services.rs');
hasAll(services, [
  'event_bus: Option<TransactionalEventBus>',
  'pub fn with_event_bus',
  'DomainEvent::CommentUpdated',
  'DomainEvent::CommentStatusChanged',
  'comment_status_wire',
  'publish_comment_created_in_tx',
  'publish_comment_updated_in_tx',
  'publish_comment_status_changed_in_tx',
  'publish_comment_deleted_in_tx',
  'DomainEvent::CommentCreated',
  'DomainEvent::CommentDeleted',
  '.publish_bound_in_tx(',
  'comment_thread::find_or_create_in_tx(',
  '.insert_on::<comment::Entity>(',
  'comment_thread::refresh_counters_on_locked_thread(',
], 'comments owner service');
hasNone(services, ['Err(_) => comment_thread::Entity::find()'], 'comments owner service');
const lifecycleEvents = registry.events ?? [];
if (lifecycleEvents.map(event => event.type).sort().join('|') !== 'comment.created|comment.deleted|comment.status_changed|comment.updated') fail('comments lifecycle event registry drift');
for (const event of lifecycleEvents) {
  if (event.owner !== 'comments' || event.publication !== 'rustok_core::events::TransactionalEventBus::publish_bound_in_tx' || event.consumer !== 'blog' || event.projection_status !== 'implemented_static_only') fail(`lifecycle event metadata drift for ${event.type}`);
}
const implStart = ports.indexOf(providerImpl);
if (implStart === -1) fail('ports.rs missing in-process provider impl');
const implPorts = ports.slice(implStart);
for (const op of port.write_operations) {
  const idx = implPorts.indexOf(`async fn ${op}`);
  if (idx === -1) fail(`ports.rs missing write operation ${op}`);
  const next = implPorts.indexOf('\n    async fn ', idx + 1);
  const body = implPorts.slice(idx, next === -1 ? implPorts.length : next);
  if (!body.includes('context.require_policy(PortCallPolicy::write())?')) fail(`${op} does not require shared write policy`);
}
for (const op of port.read_operations) {
  const idx = implPorts.indexOf(`async fn ${op}`);
  if (idx === -1) fail(`ports.rs missing read operation ${op}`);
  const next = implPorts.indexOf('\n    async fn ', idx + 1);
  const body = implPorts.slice(idx, next === -1 ? implPorts.length : next);
  if (!body.includes('context.require_policy(PortCallPolicy::read())?')) fail(`${op} does not require shared read policy`);
}

if (registry.evidence.static_matrix !== evidencePath) fail('static matrix registry path drift');
if (registry.evidence.port_boundary_runner !== portBoundaryVerifierPath) fail('comments port verifier registry path drift');
if (registry.evidence.port_boundary_self_test !== portBoundarySelfTestPath) fail('comments port self-test registry path drift');
if (evidence.schema_version !== 2 || evidence.surface !== 'comments_thread_port_boundary' || evidence.role !== 'provider') fail('comments port matrix schema/identity drift');
if (evidence.generated_from !== registryPath || evidence.status !== registry.contract_tests.status) fail('evidence header drift');
if (evidence.compile_policy !== 'not_run_by_request' || evidence.runtime_status !== 'pending') fail('comments port matrix execution policy drift');
if (registry.contract_tests.status !== 'source_verified_no_compile' || registry.contract_tests.runtime_status !== 'pending' || registry.contract_tests.runner !== portBoundaryVerifierPath) fail('comments contract-test status/runner drift');
if (!sameSet(evidence.profiles?.source_verified ?? [], registry.contract_tests.source_profiles ?? [])) fail('source-verified profile drift');
if (!sameSet(evidence.profiles?.pending ?? [], registry.contract_tests.pending_profiles ?? [])) fail('pending profile drift');
if (!sameSet(registry.contract_tests.source_profiles ?? [], ['in_process'])) fail('in-process source profile drift');
if (!sameSet(registry.contract_tests.pending_profiles ?? [], ['remote_adapter_placeholder'])) fail('remote pending profile drift');
const registryCases = registry.contract_tests.cases.map(c => c.operation).sort().join('|');
const evidenceCases = evidence.cases.map(c => c.operation).sort().join('|');
if (registryCases !== evidenceCases || !sameSet(evidence.cases.map(c => c.operation), expectedOperations)) fail('evidence case matrix drift');
for (const entry of evidence.cases) if (entry.runtime_evidence !== 'pending') fail(`evidence runtime promotion for ${entry.operation}`);
for (const entry of registry.contract_tests.cases) if (entry.runtime_evidence !== 'pending') fail(`registry runtime promotion for ${entry.operation}`);
if (evidence.fallback_smoke.status !== 'planned' || evidence.fallback_smoke.runtime_evidence !== 'pending') fail('evidence fallback status drift');
if (registry.contract_tests.fallback_smoke.status !== 'planned' || registry.contract_tests.fallback_smoke.runtime_evidence !== 'pending') fail('registry fallback status drift');

if (/^\s*contract_version\s*=/m.test(manifest)) fail('manifest retains a legacy Comments contract version');
if (runtimeSmoke.generated_from !== registryPath || runtimeSmoke.runner !== registry.evidence.runtime_order_smoke_runner || runtimeSmoke.status !== 'executable_no_compile' || !isCurrentCommentsThreadContract(runtimeSmoke)) fail('runtime order smoke header drift');
const fallbackProfiles = registry.contract_tests.fallback_smoke.profiles.slice().sort().join('|');
const smokeProfiles = runtimeSmoke.fallback_profiles.slice().sort().join('|');
if (fallbackProfiles !== smokeProfiles) fail('runtime order fallback profile drift');
const fallbackModes = registry.contract_tests.fallback_smoke.degraded_modes.slice().sort().join('|');
const smokeModes = runtimeSmoke.degraded_modes.slice().sort().join('|');
if (fallbackModes !== smokeModes) fail('runtime order degraded mode drift');
for (const c of runtimeSmoke.cases) {
  const body = implPorts.slice(implPorts.indexOf(`async fn ${c.operation}`));
  for (const marker of c.source_order) {
    if (!body.includes(marker)) fail(`${c.operation} runtime order source marker missing ${marker}`);
  }
}

if (registry.evidence.thread_write_invariants !== threadWriteEvidencePath) fail('thread write evidence path drift');
if (registry.evidence.thread_write_invariants_runner !== threadWriteVerifierPath) fail('thread write verifier path drift');
if (registry.evidence.thread_write_invariants_self_test !== threadWriteSelfTestPath) fail('thread write self-test path drift');
if (registry.evidence.thread_storage_unit_test !== storageTestPath) fail('thread storage test path drift');
if (registry.evidence.thread_write_invariants_test !== 'crates/modules/rustok-comments/tests/thread_write_invariants.rs') fail('thread write test path drift');
if (registry.evidence.thread_creation_concurrency_test !== 'crates/modules/rustok-comments/tests/thread_creation_concurrency.rs') fail('thread creation test path drift');
if (threadWriteEvidence.schema_version !== 4) fail('thread write evidence schema_version drift');
if (threadWriteEvidence.module !== 'comments' || threadWriteEvidence.surface !== 'thread_write_invariants' || threadWriteEvidence.owner !== 'rustok-comments') fail('thread write evidence identity drift');
if (threadWriteEvidence.status !== 'executable_no_run' || threadWriteEvidence.compile_policy !== 'production_lib_check') fail('thread write evidence status drift');
const threadWriteCases = threadWriteEvidence.cases.map(c => c.name).sort().join('|');
if (threadWriteCases !== [
  'bulk_bypass_rejection',
  'exact_active_comment_count',
  'historical_counter_repair',
  'historical_position_repair',
  'bound_identity_and_failure_rollback',
  'identity_recheck_under_lock',
  'postgres_concurrent_create_delete',
  'postgres_concurrent_first_thread_creation',
  'serialized_position_allocation',
  'status_only_update_preserves_count',
].sort().join('|')) fail('thread write evidence case matrix drift');

const threadContract = threadWriteEvidence.production_contract ?? {};
for (const [key, expected] of Object.entries({
  position_owner: 'crates/modules/rustok-comments/src/entities/comment.rs',
  counter_and_identity_owner: 'crates/modules/rustok-comments/src/entities/comment_thread.rs',
  thread_service: 'crates/modules/rustok-comments/src/services.rs',
  entities_module: entitiesModulePath,
  storage_unit_test: storageTestPath,
  identity_lock_entity: 'crates/modules/rustok-comments/src/entities/comment_thread_identity_lock.rs',
  counter_repair_migration: 'crates/modules/rustok-comments/src/migrations/m20260723_000008_repair_comment_thread_counters.rs',
  identity_lock_migration: 'crates/modules/rustok-comments/src/migrations/m20260723_000009_add_comment_thread_identity_locks.rs',
  migration_registry: 'crates/modules/rustok-comments/src/migrations/mod.rs',
  write_invariant_test: registry.evidence.thread_write_invariants_test,
  first_thread_test: registry.evidence.thread_creation_concurrency_test,
  postgres_environment: 'RUSTOK_COMMENTS_TEST_DATABASE_URL',
})) {
  if (threadContract[key] !== expected) fail(`thread write ${key} drift`);
}

// The dedicated thread-write source gate checks the owner SQL order and its
// authored regression harnesses. The FBA gate records and validates that chain.
const portBoundaryVerifier = read(portBoundaryVerifierPath);
hasAll(portBoundaryVerifier, [
  'comments_thread_port_boundary',
  'source_verified_no_compile',
  'remote_adapter_placeholder',
  'PortCallPolicy::write()',
  'PortCallPolicy::read()',
  'CommentStatus::Approved',
  'verify:comments:port-boundary',
], 'comments port boundary verifier');
const portBoundarySelfTest = read(portBoundarySelfTestPath);
hasAll(portBoundarySelfTest, [
  'accepts the Comments in-process provider source boundary',
  'rejects a missing provider operation',
  'rejects a write operation without shared policy',
  'rejects public reads that delegate to the authenticated list',
  'rejects public projection without approved-only filtering',
  'rejects missing typed database error mapping',
  'rejects source promotion of the remote placeholder',
  'rejects runtime promotion without retained execution',
], 'comments port boundary self-test');
const threadWriteVerifier = read(threadWriteVerifierPath);
hasAll(threadWriteVerifier, [
  'identity_lock::Entity::update_many()',
  'lookup.one(txn).await?',
  'mod thread_storage_tests;',
  'thread_insert_error_aborts_the_identity_reservation',
  'postgres_concurrent_first_comments_share_one_thread',
  'status_only_thread_update_preserves_comment_count',
  'postgres_concurrent_creates_and_delete_preserve_thread_invariants',
], 'thread write invariant verifier');
const threadWriteSelfTest = read(threadWriteSelfTestPath);
hasAll(threadWriteSelfTest, [
  'thread write verifier accepts the owner invariant contract',
  'rejects a missing identity row lock',
  'rejects allocation before obtaining the thread lock',
  'rejects counter recomputation without the live-row predicate',
  'rejects a missing scoped lookup after the identity lock',
  'rejects missing insert error propagation',
  'rejects missing first-thread concurrency harness',
], 'thread write invariant self-test');

const plan = read('crates/modules/rustok-comments/docs/implementation-plan.md');
hasAll(plan, [
  '- FBA status: `boundary_ready`',
  'Comments FBA registry schema v4',
  'comments-fba-registry.json',
  'CommentsThreadPort',
  'comments-contract-test-static-matrix.json',
  'verify:comments:port-boundary',
  'test:verify:comments:port-boundary',
  'source_verified_no_compile',
  'remote adapter remains pending',
  registry.evidence.runtime_order_smoke,
  registry.evidence.thread_write_invariants,
  registry.evidence.thread_storage_unit_test,
  'UNIQUE(thread_id, position)',
  'RUSTOK_COMMENTS_TEST_DATABASE_URL',
  'concurrent PostgreSQL',
  'identity-lock',
  'thread_creation_concurrency',
  'thread_storage_tests',
  'Unrelated storage',
  'verify:comments:thread-write-invariants',
  'test:verify:comments:thread-write-invariants',
  'test:verify:comments:fba',
], 'local plan');
const central = read('docs/modules/registry.md');
hasAll(central, ['| `comments` |', 'crates/modules/rustok-comments/contracts/comments-fba-registry.json', registry.evidence.runtime_order_smoke, '`in_progress` | `boundary_ready`'], 'central registry');

console.log('[verify-comments-fba] Comments FBA provider metadata, source-verified in-process port boundary, exact source-gate chain, runtime-order evidence, bound thread storage harness, transactional thread writes, and first-thread identity serialization are consistent');
