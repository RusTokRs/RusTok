#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";

const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(".");
const failures = [];

function repoPath(relativePath) {
  return path.join(repoRoot, relativePath);
}

function read(relativePath) {
  const target = repoPath(relativePath);
  if (!existsSync(target)) {
    failures.push(`${relativePath}: expected file is missing`);
    return "";
  }
  return readFileSync(target, "utf8");
}

function requireMarker(source, marker, label) {
  if (!source.includes(marker)) failures.push(`${label}: missing ${marker}`);
}

function requireNoMarker(source, marker, label) {
  if (source.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
}

const commentPath = "crates/modules/rustok-comments/src/entities/comment.rs";
const threadPath = "crates/modules/rustok-comments/src/entities/comment_thread.rs";
const entitiesModulePath = "crates/modules/rustok-comments/src/entities/mod.rs";
const storageTestPath =
  "crates/modules/rustok-comments/src/entities/thread_storage_tests.rs";
const identityEntityPath =
  "crates/modules/rustok-comments/src/entities/comment_thread_identity_lock.rs";
const servicesPath = "crates/modules/rustok-comments/src/services.rs";
const counterMigrationPath =
  "crates/modules/rustok-comments/src/migrations/m20260723_000008_repair_comment_thread_counters.rs";
const identityMigrationPath =
  "crates/modules/rustok-comments/src/migrations/m20260723_000009_add_comment_thread_identity_locks.rs";
const migrationRegistryPath = "crates/modules/rustok-comments/src/migrations/mod.rs";
const writeTestPath = "crates/modules/rustok-comments/tests/thread_write_invariants.rs";
const firstThreadTestPath =
  "crates/modules/rustok-comments/tests/thread_creation_concurrency.rs";
const evidencePath =
  "crates/modules/rustok-comments/contracts/evidence/comments-thread-write-invariants.json";
const planPath = "crates/modules/rustok-comments/docs/implementation-plan.md";

const comment = read(commentPath);
const thread = read(threadPath);
const entitiesModule = read(entitiesModulePath);
const storageTest = read(storageTestPath);
const identityEntity = read(identityEntityPath);
const services = read(servicesPath);
const counterMigration = read(counterMigrationPath);
const identityMigration = read(identityMigrationPath);
const migrationRegistry = read(migrationRegistryPath);
const writeTest = read(writeTestPath);
const firstThreadTest = read(firstThreadTestPath);
const plan = read(planPath);
let evidence = null;
try {
  evidence = JSON.parse(read(evidencePath));
} catch (error) {
  failures.push(`${evidencePath}: invalid JSON: ${error.message}`);
}

function requireOrder(source, markers, label) {
  let cursor = 0;
  for (const marker of markers) {
    const found = source.indexOf(marker, cursor);
    if (found < 0) {
      failures.push(`${label}: missing or out of order ${marker}`);
      return;
    }
    cursor = found + marker.length;
  }
}

for (const [source, label] of [
  [comment, commentPath],
  [thread, threadPath],
  [identityEntity, identityEntityPath],
]) {
  requireNoMarker(source, "pub tenant_id:", label);
  requireNoMarker(source, "async fn before_save(", label);
}

requireOrder(comment, [
  "async fn next_position_on_locked_thread(",
  ".rows::<Entity>()",
  "Column::ThreadId.eq(thread_id)",
  ".order_by_desc(Column::Position)",
  ".checked_add(1)",
], commentPath);

const counterStart = thread.indexOf("async fn refresh_counters_on_locked_thread(");
const identityWrite = thread.slice(0, counterStart);
requireOrder(identityWrite, [
  "async fn find_or_create_in_tx(",
  "if txn.get_database_backend() == DbBackend::Sqlite",
  "Entity::update_many()",
  "storage.predicate::<Entity>()",
  "let lookup = storage",
  ".lock_exclusive()",
  "lookup.clone().one(txn).await?",
  ".upsert_on::<identity_lock::Entity>(",
  "identity_lock::Entity::update_many()",
  "storage.predicate::<identity_lock::Entity>()",
  "locked.rows_affected != 1",
  "lookup.one(txn).await?",
  "storage.insert_on::<Entity>(txn, [thread.clone()]).await?",
], `${threadPath}: serialized first-thread creation`);

requireOrder(thread.slice(counterStart), [
  "async fn refresh_counters_on_locked_thread(",
  ".rows::<comment::Entity>()",
  "comment::Column::ThreadId.eq(thread_id)",
  "comment::Column::DeletedAt.is_null()",
  "Func::count(",
  "Func::max(",
  "i32::try_from(count)",
  "comment_count: Set(count)",
  "last_commented_at: Set(latest)",
  "storage.predicate::<Entity>()",
  "updated.rows_affected != 1",
], `${threadPath}: counter recomputation`);

const createStart = services.indexOf("async fn create_comment_in_tx(");
const createEnd = services.indexOf("async fn get_comment(", createStart);
requireOrder(services.slice(createStart, createEnd), [
  "comment_thread::find_or_create_in_tx(txn, storage",
  "comment::next_position_on_locked_thread(txn, storage, thread.id)",
  ".insert_on::<comment::Entity>(",
  "comment_thread::refresh_counters_on_locked_thread(txn, storage, thread.id)",
  "self.publish_comment_created_in_tx(",
], `${servicesPath}: owner create command`);
requireNoMarker(identityWrite, "Err(_) =>", `${threadPath}: storage errors`);
requireNoMarker(identityWrite, "THREAD_IDENTITY_CONFLICT_MARKER", `${threadPath}: storage errors`);

for (const marker of ["#[cfg(test)]", "mod thread_storage_tests;"]) {
  requireMarker(entitiesModule, marker, entitiesModulePath);
}
for (const marker of [
  "canonical_thread_reuses_only_the_bound_identity",
  "thread_insert_error_aborts_the_identity_reservation",
  "fixture thread insert failed",
  "txn.rollback().await.unwrap()",
]) requireMarker(storageTest, marker, storageTestPath);

for (const marker of [
  '#[sea_orm(table_name = "comment_thread_identity_locks")]',
  "pub target_type: String",
  "pub target_id: Uuid",
]) requireMarker(identityEntity, marker, identityEntityPath);

for (const marker of [
  "DatabaseBackend::Postgres",
  "DatabaseBackend::Sqlite",
  "UPDATE comment_threads",
  "COUNT(comment_row.id)::INTEGER",
  "ROW_NUMBER() OVER",
  "PARTITION BY thread_id",
  "ORDER BY position ASC, created_at ASC, id ASC",
  ".unique()",
  'name("idx_comments_thread_position")',
]) {
  requireMarker(counterMigration, marker, counterMigrationPath);
}

for (const marker of [
  "CommentThreadIdentityLocks::Table",
  "CommentThreadIdentityLocks::TenantId",
  "CommentThreadIdentityLocks::TargetType",
  "CommentThreadIdentityLocks::TargetId",
  'name("idx_comment_thread_identity_locks_identity")',
  ".unique()",
]) {
  requireMarker(identityMigration, marker, identityMigrationPath);
}

for (const marker of [
  "mod m20260723_000008_repair_comment_thread_counters;",
  "Box::new(m20260723_000008_repair_comment_thread_counters::Migration)",
  "mod m20260723_000009_add_comment_thread_identity_locks;",
  "Box::new(m20260723_000009_add_comment_thread_identity_locks::Migration)",
]) {
  requireMarker(migrationRegistry, marker, migrationRegistryPath);
}

for (const marker of [
  "owner_writes_allocate_positions_and_repair_stale_counts",
  "status_only_thread_update_preserves_comment_count",
  "unique_position_index_rejects_direct_duplicate",
  "postgres_concurrent_creates_and_delete_preserve_thread_invariants",
  "RUSTOK_COMMENTS_TEST_DATABASE_URL",
  "tokio::join!",
  "max_connections(1)",
  'SET search_path TO "{schema_name}", public',
  "assert_eq!(positions, vec![1, 2, 3])",
  "assert_eq!(thread.comment_count, active_count as i32)",
]) {
  requireMarker(writeTest, marker, writeTestPath);
}

for (const marker of [
  "postgres_concurrent_first_comments_share_one_thread",
  "CommentsService::new(test_db.db_a.clone())",
  "CommentsService::new(test_db.db_b.clone())",
  "tokio::join!",
  "assert_eq!(first.thread_id, second.thread_id)",
  "assert_eq!(positions, HashSet::from([1, 2]))",
  "assert_eq!(threads.len(), 1)",
  "assert_eq!(threads[0].comment_count, 2)",
  "RUSTOK_COMMENTS_TEST_DATABASE_URL",
]) {
  requireMarker(firstThreadTest, marker, firstThreadTestPath);
}

if (evidence) {
  if (evidence.schema_version !== 4) failures.push(`${evidencePath}: schema_version drift`);
  if (
    evidence.module !== "comments" ||
    evidence.surface !== "thread_write_invariants" ||
    evidence.owner !== "rustok-comments"
  ) {
    failures.push(`${evidencePath}: identity drift`);
  }
  if (evidence.status !== "executable_no_run") failures.push(`${evidencePath}: status drift`);
  if (evidence.compile_policy !== "production_lib_check") {
    failures.push(`${evidencePath}: compile policy drift`);
  }
  const contract = evidence.production_contract ?? {};
  for (const [key, expected] of Object.entries({
    position_owner: commentPath,
    counter_and_identity_owner: threadPath,
    thread_service: servicesPath,
    entities_module: entitiesModulePath,
    storage_unit_test: storageTestPath,
    identity_lock_entity: identityEntityPath,
    counter_repair_migration: counterMigrationPath,
    identity_lock_migration: identityMigrationPath,
    migration_registry: migrationRegistryPath,
    write_invariant_test: writeTestPath,
    first_thread_test: firstThreadTestPath,
    postgres_environment: "RUSTOK_COMMENTS_TEST_DATABASE_URL",
  })) {
    if (contract[key] !== expected) failures.push(`${evidencePath}: ${key} drift`);
  }
  const cases = new Set((evidence.cases ?? []).map((entry) => entry.name));
  for (const requiredCase of [
    "serialized_position_allocation",
    "exact_active_comment_count",
    "status_only_update_preserves_count",
    "historical_counter_repair",
    "historical_position_repair",
    "bulk_bypass_rejection",
    "identity_recheck_under_lock",
    "bound_identity_and_failure_rollback",
    "postgres_concurrent_create_delete",
    "postgres_concurrent_first_thread_creation",
  ]) {
    if (!cases.has(requiredCase)) failures.push(`${evidencePath}: missing case ${requiredCase}`);
  }
}

for (const marker of [
  "comments-thread-write-invariants.json",
  "thread_write_invariants",
  "UNIQUE(thread_id, position)",
  "RUSTOK_COMMENTS_TEST_DATABASE_URL",
  "concurrent PostgreSQL",
  "identity-lock",
  "thread_creation_concurrency",
  "thread_storage_tests",
  "stable identity lock",
  "after acquiring the lock",
]) {
  requireMarker(plan, marker, planPath);
}

if (failures.length > 0) {
  console.error("comments thread write invariant verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("comments thread write invariant verification passed");
