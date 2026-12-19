#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  blogProjectionProductionCode,
  blogProjectionRestartWiringFailures,
  hasBlogProjectionRegistration,
  hasBlogProjectionRevisionIncrement,
  hasBlogProjectionRevisionWrite,
} from './blog-comment-projection-wiring.mjs';

const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const failures = [];
const files = {
  evidence: 'crates/modules/rustok-blog/contracts/evidence/blog-comments-event-projection.json',
  registry: 'crates/modules/rustok-blog/contracts/blog-fba-registry.json',
  handler: 'crates/modules/rustok-blog/src/services/comment_projection.rs',
  unitTest: 'crates/modules/rustok-blog/src/services/comment_projection/tests.rs',
  serviceExports: 'crates/modules/rustok-blog/src/services/mod.rs',
  postEntity: 'crates/modules/rustok-blog/src/entities/blog_post.rs',
  commentService: 'crates/modules/rustok-blog/src/services/comment.rs',
  generationMigration: 'crates/modules/rustok-blog/src/migrations/m20261208_000001_add_blog_comment_projection_revision.rs',
  entity: 'crates/modules/rustok-blog/src/entities/blog_comment_projection_delivery.rs',
  migration: 'crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema.rs',
  migrationTable: 'crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema/schema/tables/comment_projection_deliveries.rs',
  module: 'crates/modules/rustok-blog/src/module.rs',
  postgres: 'crates/modules/rustok-blog/tests/comment_projection_postgres_test.rs',
  restart: 'crates/modules/rustok-blog/tests/comment_projection_restart_postgres_test.rs',
  duplicateRace: 'crates/modules/rustok-blog/tests/comment_projection_duplicate_race_postgres_test.rs',
  dispatcherDuplicate: 'crates/modules/rustok-blog/tests/comment_projection_dispatcher_duplicate_postgres_test.rs',
  snapshot: 'crates/modules/rustok-blog/src/integrations/public_comments_snapshot.rs',
  plan: 'crates/modules/rustok-blog/docs/implementation-plan.md',
};

function read(relativePath) {
  const target = path.join(repoRoot, relativePath);
  if (!fs.existsSync(target)) {
    failures.push(relativePath + ': missing file');
    return '';
  }
  return fs.readFileSync(target, 'utf8');
}

function parse(relativePath) {
  try {
    return JSON.parse(read(relativePath));
  } catch (error) {
    failures.push(relativePath + ': invalid JSON: ' + error.message);
    return null;
  }
}

function requireMarker(source, marker, label) {
  if (!source.includes(marker)) failures.push(label + ': missing ' + marker);
}

function requireNoMarker(source, marker, label) {
  if (source.includes(marker)) failures.push(label + ': forbidden stale marker ' + marker);
}

function sameSet(actual, expected) {
  return Array.isArray(actual) &&
    actual.length === expected.length &&
    [...actual].sort().join('|') === [...expected].sort().join('|');
}

const evidence = parse(files.evidence);
const registry = parse(files.registry);
const handler = read(files.handler);
const serviceExports = read(files.serviceExports);
const postEntity = read(files.postEntity);
const commentService = read(files.commentService);
const generationMigration = read(files.generationMigration);
const entity = read(files.entity);
const migration = read(files.migration);
const migrationTable = read(files.migrationTable);
const moduleSource = read(files.module);
const postgres = read(files.postgres);
const restart = read(files.restart);
const duplicateRace = read(files.duplicateRace);
const dispatcherDuplicate = read(files.dispatcherDuplicate);
const snapshot = read(files.snapshot);
const plan = read(files.plan);
const projection = registry?.event_projection;

const sourceCases = [
  'classifies_blog_comment_lifecycle_events_as_identity_only_invalidations',
  'ignores_non_blog_targets_and_unrelated_events',
  'authoritative_count_rejects_values_outside_blog_storage_range',
  'out_of_order_events_converge_to_authoritative_owner_state',
  'stale_owner_read_retries_after_a_newer_projection_commits',
  'retained_event_identity_cannot_be_reused_for_another_post',
  'invalid_owner_count_rolls_back_without_acknowledging_delivery',
  'comment_count_reconciliation_is_bounded_tenant_scoped_and_idempotent',
  'stale_reconciliation_retries_after_newer_unchanged_reconciliation',
  'stale_event_retries_after_reconciliation_commits',
];
const postgresCases = [
  'duplicate_delivery_updates_counter_and_outbox_once',
  'event_dispatcher_routes_registered_handler_and_commits_projection',
  'concurrent_created_events_converge_without_lost_updates',
  'stale_owner_read_retries_after_newer_projection_on_postgres',
  'stale_event_read_retries_after_unchanged_reconciliation_on_postgres',
  'approval_counts_once_and_update_events_preserve_the_count',
  'delete_before_create_stays_non_negative_and_replays_in_order',
  'missing_post_delivery_is_terminal_without_cross_tenant_effects',
  'outbox_failure_rolls_back_counter_and_delivery_before_retry',
];
const restartCases = [
  'restarted_handler_reuses_delivery_ledger_without_reapplying_counter',
  'restarted_process_reuses_delivery_ledger_without_reapplying_counter',
];

if (
  evidence?.schema_version !== 7 ||
  evidence?.module !== 'blog' ||
  evidence?.surface !== 'comments_event_projection' ||
  evidence?.owner !== 'rustok-blog' ||
  evidence?.provider !== 'rustok-comments'
) failures.push(files.evidence + ': identity/schema drift');

if (
  evidence?.status !== 'source_verified_no_compile' ||
  evidence?.compile_policy !== 'not_run_by_request' ||
  evidence?.runtime_status !== 'pending'
) failures.push(files.evidence + ': execution status must remain unverified');

if (
  evidence?.production_contract?.handler !== files.handler ||
  evidence?.production_contract?.delivery_entity !== files.entity ||
  evidence?.production_contract?.module_registration !== files.module ||
  evidence?.production_contract?.delivery_migration !== files.migration ||
  evidence?.production_contract?.cursor_revision_migration !== files.generationMigration
) failures.push(files.evidence + ': production source inventory drift');

if (
  evidence?.production_contract?.snapshot_cursor?.field !== 'projection_revision' ||
  evidence?.production_contract?.snapshot_cursor?.storage_field !== 'blog_posts.comment_projection_revision' ||
  evidence?.production_contract?.snapshot_cursor?.scope !== 'tenant/post' ||
  evidence?.production_contract?.snapshot_cursor?.event_id_role !== 'exact-delivery idempotency only; event IDs are never causal order' ||
  evidence?.production_contract?.snapshot_cursor?.out_of_order_cross_comment_safe !== true
) failures.push(files.evidence + ': projection cursor authority drift');

if (
  evidence?.source_harness?.status !== 'executable_no_run' ||
  evidence?.source_harness?.path !== files.unitTest ||
  evidence?.source_harness?.module !== 'services::comment_projection::tests'
) failures.push(files.evidence + ': unit harness drift');
if (!sameSet(evidence?.source_harness?.cases, sourceCases)) {
  failures.push(files.evidence + ': unit case matrix drift');
}

if (
  evidence?.postgres_harness?.status !== 'executable_no_run' ||
  evidence?.postgres_harness?.runtime_status !== 'not_run' ||
  evidence?.postgres_harness?.path !== files.postgres ||
  evidence?.postgres_harness?.environment !== 'RUSTOK_BLOG_TEST_DATABASE_URL'
) failures.push(files.evidence + ': PostgreSQL harness drift');
if (!sameSet(evidence?.postgres_harness?.cases, postgresCases)) {
  failures.push(files.evidence + ': PostgreSQL case matrix drift');
}

if (
  evidence?.restart_harness?.status !== 'executable_no_run' ||
  evidence?.restart_harness?.runtime_status !== 'not_run' ||
  evidence?.restart_harness?.path !== files.restart
) failures.push(files.evidence + ': restart harness drift');
if (!sameSet(evidence?.restart_harness?.cases, restartCases)) {
  failures.push(files.evidence + ': restart case matrix drift');
}

if (
  projection?.provider !== 'comments' ||
  projection?.handler !== 'BlogCommentProjectionHandler' ||
  projection?.delivery_ledger !== 'blog_comment_projection_deliveries' ||
  projection?.status !== 'implemented_static_only' ||
  projection?.runtime_status !== 'pending' ||
  projection?.authority !== 'comments_owner_public_total' ||
  projection?.event_semantics !== 'invalidation_only' ||
  projection?.concurrency !== 'per_post_projection_revision_optimistic_retry' ||
  projection?.reconciliation !== 'one_time_persisted_comment_count_reconciliation_pending'
) failures.push(files.registry + ': projection authority/readiness drift');

if (!sameSet(projection?.events ?? [], [
  'comment.created',
  'comment.updated',
  'comment.status_changed',
  'comment.deleted',
])) failures.push(files.registry + ': lifecycle event set drift');

if (
  projection?.source_harness?.path !== files.unitTest ||
  projection?.postgres_harness?.path !== files.postgres ||
  projection?.restart_harness?.path !== files.restart ||
  projection?.duplicate_delivery_race_harness?.path !== files.duplicateRace ||
  projection?.dispatcher_duplicate_delivery_harness?.path !== files.dispatcherDuplicate
) failures.push(files.registry + ': harness path drift');

const snapshotInvalidation = projection?.snapshot_invalidation ?? {};
if (
  snapshotInvalidation.source !== 'blog_posts' ||
  snapshotInvalidation.cursor !== 'latest committed comment_projection_revision for the tenant/post' ||
  snapshotInvalidation.keying !== 'public snapshot identity includes projection_revision' ||
  snapshotInvalidation.redis_enumeration !== false
) failures.push(files.registry + ': snapshot invalidation drift');

for (const marker of [
  'fn comment_projection_change(event: &DomainEvent) -> Option<CommentProjectionChange>',
  'DomainEvent::CommentCreated',
  'DomainEvent::CommentUpdated',
  'DomainEvent::CommentStatusChanged',
  'DomainEvent::CommentDeleted',
  'target_type == BLOG_POST_TARGET_TYPE',
  'fn authoritative_comment_count(total: u64) -> Result<i32, Error>',
  'const MAX_COMMENT_PROJECTION_ATTEMPTS: usize = 5',
  '.list_public_comments_for_target(',
  'ListCommentsFilter {',
  'page: 1,',
  'per_page: 1,',
  'Duration::from_secs(2)',
  '.with_causation_id(envelope.id.to_string())',
  'observed_revision',
  '.lock_exclusive()',
  'current_revision != observed_revision',
  'txn.rollback().await?;',
  'post.comment_count < 0',
  '.checked_sub(post.comment_count)',
  'blog_post::Column::CommentProjectionRevision',
  'persist_comment_projection_in_tx',
  'read_comment_projection_revision',
  'projection_revision: Set(next_projection_revision)',
  'blog_comment_projection_delivery::Entity::insert(',
  'DomainEvent::ReindexRequested',
  'if post_updated',
  '.publish_in_tx(',
  'txn.commit().await?',
  'Blog comment projection requires the Comments owner port',
]) requireMarker(handler, marker, files.handler);

for (const marker of [
  'delivery.event_id >= envelope.id',
  'order_by_desc(blog_comment_projection_delivery::Column::EventId)',
  'fn next_comment_count(comment_count: i32, delta: i32)',
  'projection_applied_delta',
]) requireNoMarker(handler, marker, files.handler);
requireNoMarker(blogProjectionProductionCode(handler), 'DomainEvent::BlogPostUpdated', files.handler);

const projectStart = handler.indexOf('async fn project(');
const projectEnd = handler.indexOf('#[async_trait]', projectStart);
const projectBody = projectStart < 0 || projectEnd < 0 ? '' : handler.slice(projectStart, projectEnd);
const ownerRead = projectBody.indexOf('read_authoritative_comment_count(');
const transactionAfterRead = projectBody.indexOf('let txn = self.db.begin().await?;', ownerRead);
const postLock = projectBody.indexOf('.lock_exclusive()', transactionAfterRead);
const revisionCheck = projectBody.indexOf('if current_revision != observed_revision', postLock);
const absoluteUpdate = projectBody.indexOf('persist_comment_projection_in_tx(&txn, &post, authoritative_count)', revisionCheck);
const receiptInsert = projectBody.indexOf('blog_comment_projection_delivery::Entity::insert(', absoluteUpdate);
const reindexPublish = projectBody.indexOf('DomainEvent::ReindexRequested', receiptInsert);
const commit = projectBody.indexOf('txn.commit().await?', reindexPublish);
if (
  ownerRead < 0 ||
  transactionAfterRead <= ownerRead ||
  postLock <= transactionAfterRead ||
  revisionCheck <= postLock ||
  absoluteUpdate <= revisionCheck ||
  receiptInsert <= absoluteUpdate ||
  reindexPublish <= receiptInsert ||
  commit <= reindexPublish
) failures.push(files.handler + ': owner read, optimistic row lock, absolute update, receipt, reindex and commit order drift');

for (const marker of [
  'pub use comment_projection::{',
  'BlogCommentProjectionHandler,',
]) requireMarker(serviceExports, marker, files.serviceExports);

requireMarker(handler, '#[cfg(test)]\nmod tests;', files.handler);
const unitTest = read(files.unitTest);
for (const marker of sourceCases) requireMarker(unitTest, 'fn ' + marker + '(', files.unitTest);
requireMarker(postEntity, 'pub comment_projection_revision: i64,', files.postEntity);
requireMarker(commentService, 'read_comment_projection_revision(&self.db, tenant_id, post_id)', files.commentService);
for (const marker of [
  'ADD COLUMN comment_projection_revision BIGINT NOT NULL DEFAULT 0 CHECK (comment_projection_revision >= 0)',
  'SELECT MAX(delivery.projection_revision)',
  'delivery.tenant_id = blog_posts.tenant_id',
  'delivery.post_id = blog_posts.id',
]) requireMarker(generationMigration, marker, files.generationMigration);

const reconcileStart = handler.indexOf('pub async fn reconcile_comment_counts(');
const reconcileBody = handler.slice(reconcileStart, projectStart);
const reconcileRead = reconcileBody.indexOf('read_authoritative_comment_count(');
const reconcileLock = reconcileBody.indexOf('.lock_exclusive()', reconcileRead);
const reconcileCheck = reconcileBody.indexOf('if current_revision != observed_revision', reconcileLock);
const reconcileWrite = reconcileBody.indexOf('persist_comment_projection_in_tx(&txn, &current_post, authoritative_count)', reconcileCheck);
const reconcileReindex = reconcileBody.indexOf('DomainEvent::ReindexRequested', reconcileWrite);
if (
  reconcileStart < 0 ||
  reconcileRead < 0 ||
  reconcileLock <= reconcileRead ||
  reconcileCheck <= reconcileLock ||
  reconcileWrite <= reconcileCheck ||
  reconcileReindex <= reconcileWrite
) failures.push(files.handler + ': reconciliation must share the durable generation write after the owner read and row lock');

const persistStart = handler.indexOf('async fn persist_comment_projection_in_tx(');
const writeBody = persistStart < 0 ? '' : handler.slice(persistStart);
if (!hasBlogProjectionRevisionIncrement(writeBody)) failures.push(files.handler + ': revision must advance with checked_add(1)');
if (!hasBlogProjectionRevisionWrite(writeBody)) failures.push(files.handler + ': the new revision must be persisted on the parent row');
for (const marker of [
  '.filter(blog_post::Column::CommentProjectionRevision.eq(post.comment_projection_revision))',
  'result.rows_affected == 1',
]) requireMarker(writeBody, marker, files.handler);

for (const marker of [
  'pub event_id: Uuid,',
  'pub tenant_id: Uuid,',
  'pub comment_id: Uuid,',
  'pub post_id: Uuid,',
  'pub delta: i32,',
  'pub projection_revision: i64,',
]) requireMarker(entity, marker, files.entity);

for (const marker of [
  'BlogCommentProjectionDeliveries',
  'ProjectionRevision',
]) requireMarker(migration, marker, files.migration);
for (const marker of [
  'ColumnDef::new(BlogCommentProjectionDeliveries::ProjectionRevision)',
  '.big_integer()',
  '.not_null()',
  '.default(0)',
  'idx_blog_comment_projection_deliveries_tenant_post_revision',
]) requireMarker(migrationTable, marker, files.migrationTable);

if (!hasBlogProjectionRegistration(moduleSource)) {
  failures.push(files.module + ': Blog module must inject the host Events bus and optional CommentsThreadPort into its projection handler');
}
for (const marker of [
  'module_registers_comment_projection_handler_with_host_routing',
  'blog_comment_projection',
  'blog_target_deletion_routes',
  'DomainEvent::CommentCreated',
  'DomainEvent::CommentUpdated',
  'DomainEvent::CommentStatusChanged',
  'DomainEvent::CommentDeleted',
]) requireMarker(moduleSource, marker, files.module);

for (const marker of [
  'async fn duplicate_delivery_updates_counter_and_outbox_once()',
  'async fn event_dispatcher_routes_registered_handler_and_commits_projection()',
  'async fn concurrent_created_events_converge_without_lost_updates()',
  'async fn stale_owner_read_retries_after_newer_projection_on_postgres()',
  'async fn stale_event_read_retries_after_unchanged_reconciliation_on_postgres()',
  'async fn approval_counts_once_and_update_events_preserve_the_count()',
  'async fn delete_before_create_stays_non_negative_and_replays_in_order()',
  'async fn missing_post_delivery_is_terminal_without_cross_tenant_effects()',
  'async fn outbox_failure_rolls_back_counter_and_delivery_before_retry()',
  'CREATE TRIGGER reject_projection_publication BEFORE INSERT ON sys_events',
]) requireMarker(postgres, marker, files.postgres);

for (const marker of [
  'async fn restarted_handler_reuses_delivery_ledger_without_reapplying_counter()',
  'async fn restarted_process_reuses_delivery_ledger_without_reapplying_counter()',
  'async fn process_restart_worker_applies_envelope_from_env()',
]) requireMarker(restart, marker, files.restart);
for (const failure of blogProjectionRestartWiringFailures(restart)) {
  failures.push(files.restart + ': ' + failure);
}

requireMarker(
  duplicateRace,
  'async fn concurrent_duplicate_envelope_commits_once_and_replays_cleanly()',
  files.duplicateRace,
);
requireMarker(
  dispatcherDuplicate,
  'async fn event_dispatcher_replays_duplicate_envelope_without_double_commit()',
  files.dispatcherDuplicate,
);

for (const marker of [
  'public_comments_projection_cursor',
  'stable_projection_revision',
  'projection_revision',
  'blog-public-comments-snapshot-v3',
  'snapshot_key(identity)',
]) requireMarker(snapshot, marker, files.snapshot);

for (const marker of [
  'degraded public-snapshot policy is fail-closed',
  'one-time',
  'reconciliation',
  'projection_revision',
  'comment_projection_postgres_test',
  'comment_projection_restart_postgres_test',
  'RUSTOK_BLOG_TEST_DATABASE_URL',
]) requireMarker(plan, marker, files.plan);

if (failures.length) {
  console.error('[verify-blog-comments-event-projection] FAIL');
  failures.forEach((failure) => console.error('- ' + failure));
  process.exit(Math.min(failures.length, 255));
}

console.log('[verify-blog-comments-event-projection] PASS authority=comments_owner_public_total ordering=projection_revision runtime=not_run');
