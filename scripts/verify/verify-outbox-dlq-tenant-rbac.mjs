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
const native = read(nativePath);

requireMarkers(controller, [
  'CurrentTenant(tenant): CurrentTenant',
  '_user: RequireLogsRead',
  'Permission::new(Resource::Logs, Action::Manage)',
  'Permission denied: logs:manage required',
  '.filter(entity::Column::Id.eq(id))',
  'sys_event_tenant_condition(',
  'tenant.id',
  "CASE WHEN payload->'tenant_id' IS NOT NULL THEN payload->>'tenant_id' ELSE payload->'event'->>'tenant_id' END) = $1",
  "CASE WHEN json_type(payload, '$.tenant_id') IS NOT NULL THEN json_extract(payload, '$.tenant_id') ELSE json_extract(payload, '$.event.tenant_id') END) = ?",
  'replay_readback_mismatch_rolls_back_on_plain_connection',
  'retained_replay_receipt_does_not_requeue_a_later_dlq_cycle',
  'replay_generation_rejects_direct_reset_and_unfenced_state_edge',
  'Query(query): Query<DlqReplayQuery>',
  'query.replay_generation',
  'replay_refusal_is_retained_after_event_fails_again',
  'optional_uuid_header(&headers)',
  'idempotency::lock_current(&txn, lease)',
  'idempotency::complete(&txn, lease, &response)',
  'replay_audit::append(&txn',
  'replay_audit::verify(&txn, &audit)',
  'replay_audit_failure_rolls_back_requeue_and_allows_same_key_retry',
  'dlq_replay_permission_is_manage_not_read',
  'tenant_condition_covers_current_and_legacy_envelope_shapes',
], controllerPath);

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
const helperStart = controller.indexOf('async fn requeue_failed_event');
const helperEnd = controller.indexOf('pub fn router()', helperStart);
const helperRegion = controller.slice(helperStart, helperEnd);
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
if (/find_by_id\(id\)/u.test(replayRegion + helperRegion)) {
  fail('DLQ replay performs an unqualified event lookup');
}
if (!helperRegion.includes('return Err(Error::NotFound);')) {
  fail('cross-tenant or missing replay targets must fail closed as not found');
}

requireMarkers(native, [
  'tenant context is required for outbox inspection',
  'tenant_slug: Some(tenant.slug)',
  'require_outbox_admin_tenant_scope(auth.tenant_id, tenant.id)',
  'query_counters(&db, backend, tenant.id)',
  'fn tenant_scoped_counters_sql(',
  'GROUP BY status',
  "tenant_id = $1::uuid OR (tenant_id IS NULL AND (CASE WHEN payload->'tenant_id' IS NOT NULL THEN payload->>'tenant_id' = $1 ELSE payload->'event'->>'tenant_id' = $1 END))",
  "tenant_id = ?1 OR (tenant_id IS NULL AND (CASE WHEN json_type(payload, '$.tenant_id') IS NOT NULL THEN json_extract(payload, '$.tenant_id') = ?1 ELSE json_extract(payload, '$.event.tenant_id') = ?1 END))",
  'operational_queries_prefer_the_tenant_column_over_payload_fallback',
  'operational_counts_do_not_cross_canonical_tenant_boundary',
], nativePath);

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
