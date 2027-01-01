#!/usr/bin/env node
// Fast source-level guardrails for outbox delivered-event retention and for the
// production call sites of the `rustok_event_bus_*` metric family.
//
// Two invariants are easy to lose in a refactor and expensive to notice in
// production:
//   1. retention must delete only rows that already reached the transport, and
//      it must be bounded per run, observable and supervised;
//   2. the event-bus metrics must be produced by the runtime, not only by the
//      telemetry crate's own tests, otherwise a dashboard on those names reads
//      zero forever.

import { readFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function readRepo(relativePath) {
  try {
    return readFileSync(path.join(repoRoot, relativePath), "utf8");
  } catch {
    failures.push(`${relativePath}: source file is missing`);
    return "";
  }
}

function requireText(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (!found) failures.push(description);
}

// --- owner: bounded retention over delivered rows ---------------------------
const retention = readRepo("crates/modules/rustok-outbox/src/retention.rs");
const retentionContract = readRepo("crates/modules/rustok-outbox/ports/src/retention.rs");
const retentionAdapter = readRepo("crates/modules/rustok-outbox/src/ports.rs");
requireText(retentionContract, "pub struct OutboxRetentionConfig", "portable retention configuration type");
requireText(retentionContract, "pub trait OutboxRetentionPort", "portable retention port");
requireText(retentionContract, "pub struct OutboxRetentionProjection", "portable retention projection");
requireText(retentionAdapter, /require_outbox_retention_policy\(&context\)\?;[\s\S]*?policy.validate\(\)\?;[\s\S]*?if self.config\(\) != policy[\s\S]*?crate::OutboxRetention::prune_once\(self\)/, "retention authority and exact policy before owner deletion");
requireText(retention, "pub struct OutboxRetention {", "owner retention pruner");
requireText(retention, "pub async fn prune_once(", "owner retention prune entry point");
requireText(retention, "sys_event_consumers", "retention must honor registered consumer event types");
requireText(retention, "sys_event_consumer_receipts", "retention must honor durable consumer acknowledgements");
requireText(retention, "Expr::cust(", "retention must recheck the consumer predicate in SQL");
requireText(
  retention,
  "pub async fn prune_once(&self) -> Result<OutboxPruneReport>",
  "retention prune signature",
);
requireText(retention, /self.config\s*\.validate\(\)/, "retention prune must validate its config");
requireText(retentionContract, "pub fn validate(&self) -> Result<(), PortError>", "retention config validation");
requireText(
  retention,
  "rustok_telemetry::metrics::record_outbox_pruned(deleted);",
  "retention prune must export how many rows it removed",
);
requireText(
  retention,
  "rustok_telemetry::metrics::record_outbox_retention_run();",
  "retention prune must export that a run completed",
);
const pruneBody = retention.slice(
  retention.indexOf("pub async fn prune_once"),
  retention.indexOf("#[cfg(test)]"),
);
requireText(
  pruneBody,
  "candidate_ids.len() as u64 >= self.config.batch_size",
  "retention prune must report whether it filled its batch",
);

const consumerStorage = readRepo("crates/libs/rustok-outbox-storage/src/consumers.rs");
requireText(consumerStorage, "register_required_event_types", "consumer event-type registration API");
requireText(consumerStorage, "acknowledge_in_transaction", "transaction-bound consumer acknowledgement API");
requireText(consumerStorage, "retire_if_drained", "consumer retirement must require a complete drain");
requireText(consumerStorage, "on_conflict", "consumer acknowledgement must be idempotent");

const outboxLib = readRepo("crates/modules/rustok-outbox/src/lib.rs");
requireText(outboxLib, "pub mod retention;", "outbox retention module export");
requireText(outboxLib, "OutboxConsumer", "generic durable consumer API must be exported");
for (const ownerExport of [
  "DEFAULT_OUTBOX_RETENTION_BATCH_SIZE",
  "OutboxPruneReport",
  "OutboxRetention",
  "OutboxRetentionConfig",
]) {
  requireText(outboxLib, ownerExport, `outbox retention re-export ${ownerExport}`);
}

// --- telemetry: the retention metric pair is registered ---------------------
const telemetryMetrics = readRepo("crates/libs/rustok-telemetry/src/metrics.rs");
requireText(
  telemetryMetrics,
  'create_int_counter(\n        "rustok_outbox_pruned_total"',
  "outbox pruned counter definition",
);
requireText(
  telemetryMetrics,
  '"rustok_outbox_retention_last_run_timestamp_seconds"',
  "outbox retention run gauge definition",
);
requireText(
  telemetryMetrics,
  "registry.register(Box::new(OUTBOX_PRUNED_TOTAL.clone()))?;",
  "outbox pruned counter registration",
);
requireText(
  telemetryMetrics,
  /registry\.register\(\s*Box::new\(\s*OUTBOX_RETENTION_LAST_RUN_TIMESTAMP_SECONDS\.clone\(\),?\s*\)\s*\)\?;/,
  "outbox retention run gauge registration",
);
requireText(
  telemetryMetrics,
  "pub fn record_outbox_pruned(count: u64)",
  "outbox pruned telemetry helper",
);
requireText(
  telemetryMetrics,
  "pub fn record_outbox_retention_run()",
  "outbox retention run telemetry helper",
);

// --- server: retention is configured, supervised and observable -------------
const settings = readRepo("apps/server/src/common/settings.rs");
const eventsSettings = readRepo("crates/modules/rustok-events-module/src/outbox_settings.rs");
const eventRuntime = readRepo("crates/modules/rustok-events-module/src/event_runtime.rs");
const localDelivery = readRepo("crates/modules/rustok-events-module/src/local_delivery.rs");
const relayWorker = readRepo("crates/modules/rustok-events-module/src/outbox_relay_worker.rs");
requireText(
  settings,
  "pub outbox_retention: OutboxRetentionSettings,",
  "events settings must expose the retention policy",
);
requireText(
  eventsSettings,
  "pub struct OutboxRetentionSettings {",
  "retention settings type",
);
requireText(eventsSettings, "fn default_outbox_retention_enabled() -> bool {", "retention default switch");
requireText(
  eventsSettings,
  "fn default_outbox_retention_batch_size() -> u64 {\n    rustok_outbox_storage::DEFAULT_RETENTION_BATCH_SIZE",
  "retention batch default must come from the owner bound",
);

const factory = readRepo("apps/server/src/services/event_transport_factory.rs");
const preparation = readRepo("crates/modules/rustok-events-module/src/runtime_preparation.rs");
requireText(
  preparation,
  /let retention\s*=\s*crate::resolve_outbox_retention\(request.db, request.retention, factory.as_ref\(\)\)\?;/,
  "Events runtime must resolve the retention policy from settings",
);
requireText(
  eventRuntime,
  "pub outbox_retention: Option<OutboxRetentionRuntimeConfig>,",
  "event runtime must carry the resolved retention policy",
);
requireText(
  eventsSettings,
  "const MAX_OUTBOX_RETENTION_DAYS: u64 = 3_650;",
  "retention window must be bounded at boot",
);
requireText(
  eventsSettings,
  /factory\s*\.retention\(&receipts.db, retention\)/,
  "resolved retention must be built by the owner",
);

const retentionMigration = readRepo("crates/utils/rustok-migrations/src/m20261118_000001_add_sys_event_consumer_retention.rs");
requireText(retentionMigration, "create_sys_event_consumer_tables", "consumer retention schema migration");

const worker = readRepo("crates/modules/rustok-events-module/src/outbox_retention_worker.rs");
requireText(worker, "pub retention: SharedOutboxRetentionPort", "selected retention runtime handle");
requireText(worker, /config\s*\.retention\s*\.prune_once\(context, config.policy\)/, "worker invokes selected retention contract");
requireText(worker, /projection\s*\.validate\(&config.policy\)/, "worker validates exact selected retention response");
requireText(
  worker,
  "pub fn spawn_outbox_retention_worker(",
  "retention worker spawn entry point",
);
requireText(
  worker,
  "match target.prune_once().await {",
  "retention worker must call the owner prune",
);
requireText(
  worker,
  "failures.fetch_add(1, Ordering::Relaxed);",
  "a failed prune run must be counted",
);
requireText(
  worker,
  "pub fn outbox_retention_supervisor_metrics_snapshot()",
  "retention supervisor metrics snapshot",
);
const workerLoop = worker.slice(
  worker.indexOf("async fn supervise_retention"),
  worker.indexOf('#[cfg(all(test, feature = "outbox-worker"))]'),
);
requireText(
  workerLoop,
  "may_admit_next_worker_operation(&stop_rx)",
  "retention worker must observe the shutdown signal before a run",
);
const stopAdmission = workerLoop.indexOf("may_admit_next_worker_operation(&stop_rx)");
const pruneAdmission = workerLoop.indexOf("match target.prune_once().await");
if (stopAdmission < 0 || pruneAdmission < 0 || stopAdmission > pruneAdmission) {
  failures.push("retention worker must check shutdown admission before starting a prune run");
}
requireText(
  workerLoop,
  "changed = stop_rx.changed() => {",
  "retention worker must wake up on shutdown between runs",
);
if (!workerLoop.includes("tokio::select!")) {
  failures.push("retention worker must not sleep through a shutdown signal");
}

const lifecycle = readRepo("apps/server/src/services/app_lifecycle.rs");
const lifecycleOwner = readRepo("crates/modules/rustok-events-module/src/worker_lifecycle.rs");
requireText(lifecycleOwner, "worker_handle!(OutboxRetentionWorkerHandle);", "retention worker lifecycle handle");
requireText(lifecycleOwner, "host.running::<OutboxRetentionWorkerHandle>(", "retention worker must validate the existing owner handle before spawning");
requireText(lifecycle, "ModuleArtifactMaintenanceInitializationLock::ensure(&runtime_ctx)", "runtime worker registration must be serialized per host generation");
requireText(lifecycle, "event_workers::start_retention_workers(", "host delegates retention worker admission to Events");
requireText(lifecycleOwner, "let Some(config) = runtime.outbox_retention.clone()", "retention worker must only start when retention is enabled");
requireText(lifecycleOwner, "host.create_and_publish(|| spawn_retention(config, host.stop_receiver()))", "retention worker starts only inside the host publication fence");
requireText(lifecycleOwner, "OutboxRetentionWorkerHandle::from_task(id, spawn_outbox_retention_worker(config, stop))", "retention worker must be spawned through the owner supervisor");
requireText(lifecycleOwner, "host.take::<OutboxRetentionWorkerHandle>()", "Events must drain the published retention handle");

const health = readRepo("apps/server/src/controllers/health.rs");
requireText(
  health,
  "fn check_runtime_workers(ctx: &ServerRuntimeContext)",
  "readiness must use the canonical runtime worker inventory",
);
requireText(
  health,
  "runtime_worker_snapshots(ctx)",
  "readiness must require the retention worker only when retention is enabled",
);

const serverMetrics = readRepo("apps/server/src/controllers/metrics.rs");
requireText(
  serverMetrics,
  "update_queue_depth(\"outbox\", i64::try_from(backlog).unwrap_or(i64::MAX));",
  "the durable bus backlog must feed the event-bus queue-depth gauge",
);
requireText(
  serverMetrics,
  /format_retention_failure_metrics\(\s*"outbox_retention",\s*outbox_retention_supervisor_metrics_snapshot\(\)\.failure_total,/,
  "retention failures must be exported",
);
requireText(
  serverMetrics,
  "for worker in runtime_worker_snapshots(ctx)",
  "Prometheus must export worker state from the canonical inventory",
);
requireText(
  serverMetrics,
  "format_runtime_worker_state(\n            worker.name,\n            worker.required,\n            worker.finished,",
  "retention worker state must be exported from its required/finished snapshot",
);

// --- local SQL acknowledgement belongs to Events, not broadcast delivery ---
requireText(preparation, /decorate\(Arc::new\(LocalEventDeliveryTransport::new\(\s*listener_bus.clone\(\)/, "Events must compose the acknowledged local target");
requireText(localDelivery, ".publish_root_envelope_and_wait(envelope)", "root envelopes must await local handlers");
requireText(localDelivery, ".listeners.publish_contract_envelope(envelope).await", "contract-wrapped roots and sealed events must await local handlers");
requireText(localDelivery, "EVENT_LOCAL_DELIVERY_FAILURE_TOTAL.fetch_add(1, Ordering::Relaxed)", "local failure must remain observable");
requireText(factory, "single_node_contract_wrapped_root_requires_acknowledged_handlers", "wrapped root regression must remain present");
requireText(relayWorker, "pub async fn verify_startup_route(&self)", "Events must expose relay startup admission");
const eventsMetrics = readRepo("crates/modules/rustok-events-module/src/outbox_metrics.rs");
requireText(serverMetrics, "runtime.scrape_outbox_metrics(ctx.db()).await", "host must use the Events metrics projection");
requireText(eventsMetrics, ".map(|config| config.metrics())", "Events must include the admitted relay's metrics");
if (/rustok_outbox::|RelayMetricsSnapshot|\.relay_config/.test(serverMetrics)) {
  failures.push("server metrics must not inspect the Outbox relay");
}
if (/struct LocalEventDeliveryTransport\s*\{/.test(factory) || /self\.local\.publish_contract\(/.test(localDelivery)) {
  failures.push("local SQL delivery must not bypass the Events acknowledged target");
}

// --- runtime: the event-bus metric family is produced by production code ----
const eventBus = readRepo("crates/libs/rustok-core/src/events/bus.rs");
requireText(
  eventBus,
  "rustok_telemetry::metrics::record_event_published(",
  "event bus publish path must record published events",
);

const dispatcher = readRepo("crates/libs/rustok-core/src/events/handler.rs");
requireText(
  dispatcher,
  "rustok_telemetry::metrics::record_event_dispatched(event_type, handler_name);",
  "handler dispatch must record dispatched events",
);
requireText(
  dispatcher,
  "rustok_telemetry::metrics::record_event_processing_duration(",
  "handler dispatch must record processing duration",
);
requireText(
  dispatcher,
  "consumer_runtime.record_publish_lag(&event_type, envelope.timestamp);",
  "dispatch must record publish-to-dispatch lag",
);

const consumer = readRepo("crates/libs/rustok-core/src/events/consumer.rs");
requireText(
  consumer,
  "rustok_telemetry::metrics::record_event_lag(event_type, lag_secs);",
  "publish lag must be exported through the event-bus lag histogram",
);

if (failures.length > 0) {
  console.error("outbox retention and event metric verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log("outbox retention and event metric verification passed");
