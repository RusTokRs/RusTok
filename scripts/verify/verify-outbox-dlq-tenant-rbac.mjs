#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-outbox-dlq-tenant-rbac] ${message}`);
  process.exit(1);
};
const requireMarkers = (source, markers, label) => {
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${label} is missing ${marker}`);
  }
};

const controllerPath = 'apps/server/src/controllers/admin_events.rs';
const nativePath = 'crates/modules/rustok-outbox/admin/src/transport/native_server_adapter.rs';
const controller = read(controllerPath);
const ownerPath = 'crates/modules/rustok-outbox/src/dlq.rs';
const owner = read(ownerPath);
const ownerTests = read('crates/modules/rustok-outbox/src/dlq/tests.rs');
const events = read('crates/modules/rustok-events-module/src/lib.rs');
const contract = read('crates/modules/rustok-outbox/ports/src/dlq.rs');
const host = read('apps/server/src/services/event_transport_factory.rs');
const bootstrap = read('apps/server/src/services/app_runtime.rs');
const native = read(nativePath);
const counters = read('crates/libs/rustok-outbox-storage/src/observation.rs');

requireMarkers(controller, [
  'CurrentTenant(tenant): CurrentTenant',
  '_user: RequireLogsRead',
  'Permission::new(Resource::Logs, Action::Manage)',
  'Permission denied: logs:manage required',
  'require_outbox_delivery(ctx)?',
  'optional_uuid_header(&headers)',
  'credential_for_admin(self.context)',
  'command.tenant_id != self.context.tenant_id',
  'command.actor_id != self.context.actor_id',
  '!= command.client_id',
  'lock_operator_authority(',
  'ensure_operator_authority(',
  'Query(query): Query<DlqReplayQuery>',
  'generation: query.replay_generation',
  'list_failed_events(',
  'replay_dlq(',
  'dlq_replay_permission_is_manage_not_read',
  'revoked_operator_session_cannot_replay_a_retained_success',
], controllerPath);
requireMarkers(owner, [
  '.filter(entity::Column::Id.eq(id))',
  'sys_event_tenant_condition(',
  "CASE WHEN payload->'tenant_id' IS NOT NULL THEN payload->>'tenant_id' ELSE payload->'event'->>'tenant_id' END",
  "CASE WHEN json_type(payload, '$.tenant_id') IS NOT NULL THEN json_extract(payload, '$.tenant_id') ELSE json_extract(payload, '$.event.tenant_id') END",
  'sys_event_payload_tenant_sql(db.get_database_backend())',
  'idempotency::lock_current(&txn, lease)',
  'idempotency::complete(&txn, lease, &response)',
  'replay_audit::append(',
  'replay_audit::verify(&txn, &audit)',
  'authority.prepare(&command).await?',
  'authority.lock(&txn).await',
  'authority.check(&txn, deadline)',
], ownerPath);
requireMarkers(ownerTests, [
  'replay_readback_mismatch_rolls_back_on_plain_connection',
  'retained_replay_receipt_does_not_requeue_a_later_dlq_cycle',
  'replay_generation_rejects_direct_reset_and_unfenced_state_edge',
  'replay_refusal_is_retained_after_event_fails_again',
  'replay_audit_failure_rolls_back_requeue_and_allows_same_key_retry',
  'tenant_condition_covers_current_and_legacy_envelope_shapes',
  'replay_authority_denial_at_commit_rolls_back_and_fences_retained_outcomes',
  'dlq_total_counts_matches_beyond_bounded_page',
], 'Outbox owner tests');
if (events.includes('pub mod outbox_dlq') || events.includes('pub use rustok_outbox::dlq::')) fail('Events still reexports native Outbox DLQ');
requireMarkers(contract, ['pub trait OutboxDlqPort', 'pub trait DlqReplayAuthority', 'type Transaction: Sync', 'row.tenant_id != request.tenant_id', 'self.command != command'], 'portable DLQ');
requireMarkers(host, ['fn select_outbox_dlq(', 'NativeOutboxDlq::new(ctx.db_clone())', 'ctx.shared_remove::<Selected>()'], 'host provider selection');
requireMarkers(bootstrap, ['select_outbox_dlq(&runtime_ctx, outbox_active)'], 'startup selects owner with admitted writer');
requireMarkers(controller, ['require_dlq_provider(ctx)?', '.list_failed_events(context, request.clone())', 'page.validate(&request)?', 'receipt.validate(&command)'], 'selected DLQ invocation and exact proof');
const production = controller.split('#[cfg(test)]\nmod tests {')[0];
if (/sys_events|entity::|idempotency::(?:admit|lock_current|complete)|replay_audit::/.test(production)) {
  fail('HTTP controller still owns Outbox persistence');
}

// Bound both checks to their own regions: an unbounded `[\s\S]*?` scan would
// match `tenant_id:`/`RequireLogsRead` from unrelated code later in the file
// (e.g. the tenant-scoping helper this gate itself requires).
const dlqQueryStruct = controller.match(/pub struct DlqQuery\s*\{[^}]*\}/u)?.[0] ?? '';
if (/\btenant_id\s*:/u.test(dlqQueryStruct)) {
  fail('DLQ query accepts a client-selected tenant_id');
}
const replayStart = controller.indexOf('async fn replay_dlq_event');
const replayEnd = controller.indexOf('async fn', replayStart + 1);
const replayRegion = replayStart >= 0
  ? controller.slice(replayStart, replayEnd === -1 ? controller.length : replayEnd)
  : '';
if (replayRegion.includes('RequireLogsRead')) {
  fail('DLQ replay is still authorized by logs:read');
}
const prepare = owner.indexOf('authority.prepare(&command).await?');
const admit = owner.indexOf('idempotency::admit(');
const lock = owner.indexOf('authority.lock(&txn).await');
const receiptLock = owner.indexOf('idempotency::lock_current(&txn, lease)');
if (!(prepare >= 0 && prepare < admit && admit < lock && lock < receiptLock)) {
  fail('operator authority must bind before admission and lock before receipt/source mutation');
}
const helperStart = owner.indexOf('async fn requeue_failed_event');
const helperEnd = owner.indexOf('fn sys_event_tenant_condition', helperStart);
const helperRegion = owner.slice(helperStart, helperEnd);
requireMarkers(helperRegion, [
  'db.begin().await',
  '.filter(entity::Column::Id.eq(id))',
  '.filter(sys_event_tenant_condition(backend, tenant_id))',
  'LockBehavior::Nowait',
  'saved.as_ref() != Some(&expected)',
  'replay_generation = replay_generation + 1',
  'replay_generation = $4',
  'replay_generation = ?4',
  'Some(next_generation)',
  'txn.commit().await',
], 'DLQ replay transaction');
if (/find_by_id\(id\)/u.test(replayRegion + owner)) {
  fail('DLQ replay performs an unqualified event lookup');
}
if (!helperRegion.includes('return Err(PortError::not_found(')) {
  fail('cross-tenant or missing replay targets must fail closed as not found');
}

requireMarkers(native, [
  'tenant context is required for outbox inspection',
  'tenant_slug: Some(tenant.slug)',
  'require_outbox_admin_tenant_scope(auth.tenant_id, tenant.id)',
  'SharedOutboxTenantDiagnostics',
  '.snapshot(tenant.id)',
  'Permission::LOGS_READ',
], nativePath);
requireMarkers(counters, [
  'pub async fn tenant_outbox_counters(',
  'fn tenant_scoped_counters_sql(',
  'GROUP BY status',
  "tenant_id = $1::uuid OR (tenant_id IS NULL AND (CASE WHEN payload->'tenant_id' IS NOT NULL THEN payload->>'tenant_id' = $1 ELSE payload->'event'->>'tenant_id' = $1 END))",
  "tenant_id = ?1 OR (tenant_id IS NULL AND (CASE WHEN json_type(payload, '$.tenant_id') IS NOT NULL THEN json_extract(payload, '$.tenant_id') = ?1 ELSE json_extract(payload, '$.event.tenant_id') = ?1 END))",
  'operational_queries_prefer_the_tenant_column_over_payload_fallback',
  'operational_counts_do_not_cross_canonical_tenant_boundary',
], 'Outbox storage diagnostics');
if (/sys_events|query_counters\(/.test(native)) {
  fail('native UI must not query Outbox storage');
}

if (native.includes('tenant.map(|tenant| tenant.slug)')) {
  fail('native bootstrap still treats tenant context as optional');
}
if (native.includes('query_scalar_i64(')) {
  fail('native bootstrap retains an unscoped arbitrary SQL counter helper');
}
if (native.includes('SELECT COUNT(*) AS value FROM sys_events WHERE status = $1"')) {
  fail('native status counters remain unscoped');
}
if (native.includes('SELECT COALESCE(MAX(retry_count), 0) AS value FROM sys_events"')) {
  fail('native retry counter remains unscoped');
}

console.log('[verify-outbox-dlq-tenant-rbac] OK');
