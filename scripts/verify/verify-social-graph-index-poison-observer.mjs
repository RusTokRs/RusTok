#!/usr/bin/env node

import { readFileSync } from "node:fs";

const files = {
  telemetryLib: readFileSync("crates/libs/rustok-telemetry/src/lib.rs", "utf8"),
  metrics: readFileSync(
    "crates/libs/rustok-telemetry/src/consumer_poison_metrics.rs",
    "utf8",
  ),
  services: readFileSync("apps/server/src/services/mod.rs", "utf8"),
  bootstrap: readFileSync(
    "apps/server/src/services/server_bootstrap.rs",
    "utf8",
  ),
  runtimeGuardrails: readFileSync(
    "apps/server/src/services/runtime_guardrails.rs",
    "utf8",
  ),
  composition: readFileSync("apps/server/src/services/app_runtime.rs", "utf8"),
  observer: readFileSync(
    "apps/server/src/services/social_graph_index_poison_observer.rs",
    "utf8",
  ),
};

const failures = [];

function requireText(name, source, text) {
  if (!source.includes(text)) {
    failures.push(`${name} is missing required marker: ${text}`);
  }
}

function forbidText(name, source, text) {
  if (source.includes(text)) {
    failures.push(`${name} contains forbidden marker: ${text}`);
  }
}

requireText(
  "telemetry lib",
  files.telemetryLib,
  "pub mod consumer_poison_metrics;",
);

for (const marker of [
  '"rustok_runtime_consumer_poison_receipts"',
  '"rustok_runtime_consumer_poison_snapshot_available"',
  '"rustok_runtime_consumer_poison_snapshot_timestamp_seconds"',
  '&["consumer", "state"]',
  '"total"',
  '"reserved"',
  '"publishing"',
  '"expired_publishing"',
  '"published"',
  '"acknowledged"',
  "pub fn record_snapshot(",
  "pub fn record_unavailable(",
  ".set(0);",
  "metric_value(u64::MAX)",
]) {
  requireText("poison metrics", files.metrics, marker);
}

for (const marker of [
  '#[cfg(feature = "mod-social_graph")]\npub mod social_graph_index_poison_observer;',
  "start_social_graph_index_poison_observer_if_enabled",
]) {
  requireText("server composition", `${files.services}\n${files.bootstrap}`, marker);
}

for (const marker of [
  "SocialGraphIndexPoisonObserverHandle",
  '"Social Graph Index poison receipt observer"',
  "RuntimeGuardrailStatus::Degraded",
]) {
  requireText("runtime guardrails", files.runtimeGuardrails, marker);
}

for (const marker of [
  "ctx.shared_get::<SharedConsumerPoisonInspectionPort>()",
  "summary.validate_for(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP)",
  "tokio::time::timeout(",
  ".summarize(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP)",
  "consumer_poison_metrics::record_snapshot(",
  "consumer_poison_metrics::record_unavailable(METRICS_CONSUMER)",
  "error.stable_code()",
  "projection remains active",
  "RUSTOK_SOCIAL_GRAPH_INDEX_POISON_POLL_MS",
  "MAX_POLL_MS: u64 = 300_000",
]) {
  requireText("poison observer", files.observer, marker);
}

for (const marker of [
  "SocialGraphPoisonObserverStartupReservation",
  "ServerRuntimeStartReservation::try_claim(",
  "SocialGraphObserverInitializationLock::ensure(ctx)",
  "published_worker_running::<SocialGraphIndexPoisonObserverHandle>",
  "reservation.commit();",
  "if stop.is_stopping()",
  "dead_observer_handle_cannot_report_successful_startup",
  "observer_reservation_serializes_competing_starters",
]) {
  requireText("poison observer lifecycle", files.observer, marker);
}
forbidText(
  "poison observer check-then-spawn must be absent",
  files.observer.split("#[cfg(test)]")[0],
  "ctx.shared_contains::<SocialGraphIndexPoisonObserverHandle>()",
);

const observerProduction = files.observer.split("#[cfg(test)]")[0];
for (const forbidden of [
  ".reserve_and_claim(",
  ".release_claim(",
  ".mark_published(",
  ".mark_acknowledged(",
  ".acknowledge_decode_failure(",
  ".move_to_dlq(",
  "DELETE FROM",
  "UPDATE iggy_consumer_poison_receipts",
  "INSERT INTO iggy_consumer_poison_receipts",
  "delivery_id =",
  "source_offset =",
  "publisher_id =",
  "stable_error_code =",
]) {
  forbidText("read-only poison observer production code", observerProduction, forbidden);
}

requireText("selected inspection composition", files.composition, "ConsumerPoisonReceiptInspector::new(");
requireText("withdrawn inspection selection", files.composition, "shared_remove::<SharedConsumerPoisonInspectionPort>()");
forbidText("observer cannot construct owner", observerProduction, "ConsumerPoisonReceiptInspector::new(");
const snapshotFailureStart = observerProduction.indexOf("match summary {");
const snapshotFailureEnd = observerProduction.indexOf("fn record_summary");
if (snapshotFailureStart < 0 || snapshotFailureEnd <= snapshotFailureStart) {
  failures.push("poison observer snapshot failure path could not be isolated");
} else {
  const snapshotFailurePath = observerProduction.slice(
    snapshotFailureStart,
    snapshotFailureEnd,
  );
  requireText(
    "poison snapshot failure path",
    snapshotFailurePath,
    "error_code = error.stable_code()",
  );
  forbidText(
    "poison snapshot failure path",
    snapshotFailurePath,
    "error = %error",
  );
}

for (const forbidden of [
  '"delivery_id"',
  '"source_stream"',
  '"source_topic"',
  '"source_partition"',
  '"source_offset"',
  '"payload"',
  '"error_code"',
  '"publisher_id"',
  '"tenant_id"',
  '"event_id"',
]) {
  forbidText("poison metric labels", files.metrics, forbidden);
}

if (failures.length > 0) {
  console.error("Social Graph Index poison observer verification failed:");
  for (const failure of failures) {
    console.error(`- ${failure}`);
  }
  process.exit(1);
}

console.log(
  "Social Graph Index poison observer verification passed: count-only bounded states, stale-value clearing, fixed consumer scope, read-only inspection, bounded failure logging, degraded task health, and delivery/privacy isolation are locked.",
);
