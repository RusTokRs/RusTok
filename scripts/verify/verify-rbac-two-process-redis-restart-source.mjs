#!/usr/bin/env node

import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? path.resolve(configuredRoot)
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (relativePath) => readFileSync(path.join(root, relativePath), "utf8");
const failures = [];
const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const normalizeWhitespace = (value) => value.replace(/\s+/g, " ").trim();
const requireNormalizedText = (source, value, label) => {
  if (!normalizeWhitespace(source).includes(normalizeWhitespace(value))) {
    failures.push(`${label}: missing ${value}`);
  }
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const requireOrdered = (source, markers, label) => {
  let cursor = 0;
  const normalized = normalizeWhitespace(source);
  for (const marker of markers) {
    const text = normalizeWhitespace(marker);
    const index = normalized.indexOf(text, cursor);
    if (index < 0) {
      failures.push(`${label}: missing or out of order ${marker}`);
      return;
    }
    cursor = index + text.length;
  }
};

const files = {
  harness: "apps/server/tests/rbac_two_process_redis_restart.rs",
  invalidation: "apps/server/src/services/rbac_cache_invalidation.rs",
  cacheTransport: "crates/modules/rustok-cache/src/service.rs",
  mutation: "apps/server/src/services/rbac_committed_mutations.rs",
  evidence:
    "crates/modules/rustok-rbac/contracts/evidence/rbac-two-process-redis-restart-source.json",
  docs: "crates/modules/rustok-rbac/docs/two-process-redis-restart-evidence.md",
  plan: "crates/modules/rustok-rbac/docs/implementation-plan.md",
  master: "docs/verification/PLATFORM_VERIFICATION_PLAN.md",
};
const sources = Object.fromEntries(
  Object.entries(files).map(([name, relativePath]) => [name, read(relativePath)]),
);

for (const marker of [
  '#[ignore = "requires PostgreSQL admin access, redis-server and subprocess execution"]',
  "separate_process_redis_fast_path_survives_restart_and_recovers_missed_publication",
  'const CHILD_TEST_NAME: &str = "rbac_redis_replica_child"',
  'const FAST_PATH_BOUND: Duration = Duration::from_secs(3)',
  'const RESTART_RECOVERY_BOUND: Duration = Duration::from_secs(8)',
  'const REPLICA_SEQUENCE_BOUND: Duration = Duration::from_secs(25)',
  'const REDIS_SERVER_BIN_ENV: &str = "RUSTOK_CACHE_REDIS_SERVER_BIN"',
  'const CHILD_RESTART_ACK_PATH_ENV: &str = "RUSTOK_RBAC_REDIS_RESTART_ACK_PATH"',
  'let restart_ack_path = workspace.path().join("restart-result.ack")',
  ".env(CHILD_RESTART_ACK_PATH_ENV, restart_ack_path)",
  'std::fs::write(&restart_ack_path, b"release-observer")?',
  "wait_for_file(&restart_ack_path, Duration::from_secs(3)).await?",
  "std::env::current_exe()",
  'child_command("observer"',
  'child_command("mutator"',
  "wait_for_redis_subscribers(&redis_url, 1, \"parent initial observer subscription\")",
  '"observer child initial subscription"',
  '"observer resubscription after Redis restart"',
  "async fn wait_for_redis_subscribers(url: &str, expected: usize, stage: &str)",
  '"Redis did not expose {expected} RBAC subscribers during {stage}"',
  'redis::cmd("PUBSUB")',
  '.arg("NUMSUB")',
  "RBAC_PERMISSION_INVALIDATION_CHANNEL",
  "let restart_user_rewarmed = RbacService::has_permission(",
  "restart user process-cache precondition was not restored before Redis outage",
  "with_postgres_database(&admin_url, &database_name",
  "fixture.spawn_child(&mut command)",
  "redis_process.terminate().await?",
  "let _restarted_redis = spawn_redis(",
  "replica_sequence_started.elapsed() > REPLICA_SEQUENCE_BOUND",
  "RbacRoleAssignmentDbWriter::new(db.clone())",
  "RbacService::replace_user_role_committed",
  "UserRole::Admin",
  "UserRole::Customer",
  "Permission::SETTINGS_MANAGE",
  "start_rbac_cache_invalidation_listener",
  "outage_result.allowed",
  "outage_result.authoritative_allowed",
  "restart_result.allowed",
]) requireText(sources.harness, marker, `${files.harness}: two-process Redis harness`);

const outageRewarmIndex = sources.harness.indexOf(
  "let restart_user_rewarmed = RbacService::has_permission(",
);
const firstRedisStopIndex = sources.harness.indexOf("redis_process.terminate().await?");
if (
  outageRewarmIndex < 0 ||
  firstRedisStopIndex < 0 ||
  outageRewarmIndex > firstRedisStopIndex
) {
  failures.push(
    `${files.harness}: outage-user process cache must be re-primed after fast-path invalidation and before Redis shutdown`,
  );
}

requireOrdered(sources.harness, [
  "let redis_process = spawn_redis(",
  "redis_process.terminate().await?",
  "let second_mutator = spawn_mutator(",
  "let outage_result: DecisionResult",
  "let _restarted_redis = spawn_redis(",
  '"observer resubscription after Redis restart"',
], `${files.harness}: real Redis outage, mutation and restart`);

for (const forbidden of [
  "drop_postgres_database_if_exists",
  "create_postgres_database",
  ".spawn()",
  "start_rbac_invalidation_generation_watchdog",
  "invalidate_all_user_permissions_cache",
  "invalidate_user_permissions_cache",
  "invalidate_user_rbac_caches",
  "UPDATE rbac_invalidation_state",
  "SET generation = generation + 1",
  "publish_user_rbac_invalidation",
  "publish_all_rbac_invalidation",
  "setup_test_db_with_migrations",
  "sqlite:",
  "VersionedCacheInvalidation::new",
  "CacheInvalidationMessage::new",
]) forbidText(sources.harness, forbidden, `${files.harness}: forbidden shortcut`);

for (const marker of [
  'pub const RBAC_PERMISSION_INVALIDATION_CHANNEL: &str = "rbac.permissions.generation.v1"',
  "const RBAC_PERMISSION_RECONCILE_INTERVAL: Duration = Duration::from_secs(30)",
  "invalidate_all_user_permissions_cache().await",
  "subscribe_local_channel",
]) requireText(sources.invalidation, marker, `${files.invalidation}: production recovery path`);

// Guard the fallible delivery barrier, not just the transport method name.
// The reconnecting worker must not trust buffered messages on recovery failure.
const redisWorker = sources.invalidation
  .split("async fn run_redis_invalidation_worker(")[1]?.split("\n}")[0] ?? "";
requireOrdered(redisWorker, [
  ".consume_subscription_with_recovery(",
  "if let Err(error) = ready_listener.recover_generation_and_clear().await",
  'return Err("RBAC post-subscribe recovery failed".into());',
  "handler_listener.handle_message(message).await",
], `${files.invalidation}: post-subscribe recovery before RBAC delivery`);

const recoveryTransport = sources.cacheTransport
  .split("pub async fn consume_subscription_with_recovery<")[1]?.split("\n    }")[0] ?? "";
requireOrdered(recoveryTransport, [
  "open_redis_invalidation_subscription(client, channel).await?",
  "recover().await?",
  "pubsub.on_message()",
  "handler(message).await",
], `${files.cacheTransport}: subscription/recovery/delivery barrier`);

const openSubscription = sources.cacheTransport
  .split("async fn open_redis_invalidation_subscription(")[1]?.split("\n}")[0] ?? "";
requireOrdered(openSubscription, [
  'redis_with_timeout("Redis invalidation subscribe", pubsub.subscribe(channel)).await?',
  "Ok(pubsub)",
], `${files.cacheTransport}: acknowledged Redis subscription`);

for (const marker of [
  "pub async fn replace_user_role_committed",
  "flush_rbac_static_relation_generation(&tx)",
  "let settlement = tx.commit().await.map_err(",
  "fence_unconfirmed_user_rbac_commit(settlement, tenant_id, user_id, true)",
  "publish_user_rbac_invalidation(cache_service, tenant_id, user_id, durable_generation)",
]) requireNormalizedText(sources.mutation, marker, `${files.mutation}: committed mutation path`);

const committedMutation = normalizeWhitespace(sources.mutation);
const generationFlush = committedMutation.indexOf(
  normalizeWhitespace("flush_rbac_static_relation_generation(&tx)"),
);
const commitBoundary = committedMutation.indexOf(
  normalizeWhitespace("let settlement = tx.commit().await.map_err("),
);
const settlementFence = committedMutation.indexOf(
  normalizeWhitespace("fence_unconfirmed_user_rbac_commit(settlement, tenant_id, user_id, true)"),
);
const publication = committedMutation.indexOf(
  normalizeWhitespace("publish_user_rbac_invalidation(cache_service, tenant_id, user_id, durable_generation)"),
);
if (
  !(
    generationFlush >= 0 &&
    generationFlush < commitBoundary &&
    commitBoundary < settlementFence &&
    settlementFence < publication
  )
) {
  failures.push(
    `${files.mutation}: generation flush must be transactional, commit settlement must be fenced, and publication must follow confirmation`,
  );
}

const evidence = JSON.parse(sources.evidence);
const evidenceChecks = [
  [evidence.status === "source_ready_unvalidated", "status must remain source_ready_unvalidated"],
  [evidence.cycle === "cycle-001", "cycle must remain cycle-001"],
  [evidence.component === "core/rbac", "component must remain core/rbac"],
  [evidence.severity === "P0", "severity must remain P0"],
  [evidence.topology?.database === "isolated_postgresql_database", "database must remain PostgreSQL"],
  [evidence.topology?.independent_os_processes === true, "OS process isolation is required"],
  [evidence.topology?.shared_process_cache === false, "process cache must not be shared"],
  [evidence.topology?.redis_server === "isolated_loopback_child_process", "isolated Redis is required"],
  [evidence.topology?.subscription_readiness_probe === "PUBSUB_NUMSUB", "NUMSUB readiness is required"],
  [evidence.fast_path_scenario?.observer_watchdog_started === false, "fast-path observer must not start watchdog"],
  [evidence.fast_path_scenario?.periodic_reconciliation_interval_ms === 30000, "listener poll must remain 30 seconds"],
  [evidence.fast_path_scenario?.maximum_decision_convergence_ms === 3000, "fast path bound must remain 3000 ms"],
  [evidence.restart_scenario?.mutation_committed_while_redis_unavailable === true, "outage commit is required"],
  [evidence.restart_scenario?.expected_outage_cached_decision === "allow", "outage cache must remain stale allow"],
  [evidence.restart_scenario?.expected_outage_authoritative_decision === "deny", "outage authority must be deny"],
  [evidence.restart_scenario?.same_observer_process_survives_restart === true, "observer continuity is required"],
  [evidence.restart_scenario?.maximum_reconnect_recovery_ms === 8000, "restart bound must remain 8000 ms"],
  [evidence.restart_scenario?.maximum_replica_sequence_ms === 25000, "sequence bound must remain 25000 ms"],
  [evidence.restart_scenario?.periodic_reconciliation_excluded === true, "periodic poll must be excluded"],
  [evidence.validation?.rust_test_executed === false, "Rust execution must not be claimed"],
  [evidence.validation?.source_verifier_executed === false, "verifier execution must not be claimed"],
  [evidence.validation?.postgresql_runtime_executed === false, "PostgreSQL execution must not be claimed"],
  [evidence.validation?.redis_runtime_executed === false, "Redis execution must not be claimed"],
  [evidence.validation?.subprocess_runtime_executed === false, "subprocess execution must not be claimed"],
  [evidence.remaining_gates?.cli_repair_live_replica_evidence === false, "CLI repair gate must remain open"],
  [evidence.remaining_gates?.full_multi_replica_gate_complete === false, "full gate must remain open"],
  [evidence.cursor_advanced === false, "cursor must not advance"],
];
for (const [passed, message] of evidenceChecks) {
  if (!passed) failures.push(`${files.evidence}: ${message}`);
}

for (const marker of [
  "one long-lived observer process",
  "PUBSUB NUMSUB",
  "does not start the durable-generation watchdog",
  "only available cross-process invalidation path inside this bound",
  "stops the isolated Redis process",
  "existing observer process must reconnect",
  "finish within twenty-five seconds",
  "cannot be attributed to the database poll fallback",
  "source_ready_unvalidated",
  "live CLI system-role repair propagation",
  "full multi-replica P0 gate remains open",
]) requireNormalizedText(sources.docs, marker, `${files.docs}: evidence boundary`);

for (const marker of [
  "### P0 — runtime evidence",
  "Execute #2856 Redis available/outage/restart recovery",
  "Execute #2862 registered-CLI repair propagation",
  "Status: `in_progress`",
]) requireNormalizedText(sources.plan, marker, `${files.plan}: owner gate`);

for (const marker of [
  "Current item: `core/rbac`",
  "Next item: `core/rbac`",
  "Redis available/outage/restart packet #2856",
  "CLI repair propagation #2862",
]) requireNormalizedText(sources.master, marker, `${files.master}: active cursor`);

if (failures.length > 0) {
  console.error("RBAC two-process Redis restart source verification failed:");
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "✔ source-ready RBAC two-process Redis harness holds the recovered observer through parent NUMSUB proof, re-primes the outage-user process-cache precondition after fast-path invalidation, labels subscription phases, retains completed Redis execution in the handoff, and keeps the CLI runtime gate open",
);
