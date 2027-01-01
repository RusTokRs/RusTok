#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..", "..");
const read = (file) => fs.readFileSync(path.join(root, file), "utf8");

const evidence = JSON.parse(read(
  "crates/modules/rustok-pages/contracts/evidence/pages-event-delivery-profile-parity-source.json",
));
const harness = read("apps/server/tests/pages_event_delivery_profiles_sqlite.rs");
const factory = read("apps/server/src/services/event_transport_factory.rs");
const eventsPreparation = read("crates/modules/rustok-events-module/src/runtime_preparation.rs");
const gate = read("apps/server/src/services/tenant_generation_delivery_gate.rs");
const port = read("apps/server/src/services/pages_cache_invalidation.rs");
const relay = read("crates/modules/rustok-outbox/src/relay.rs");
const failures = [];

const need = (text, marker, label) => {
  if (!text.includes(marker)) failures.push(`${label}: missing ${marker}`);
};
const forbid = (text, marker, label) => {
  if (text.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
};
const ordered = (text, markers, label) => {
  let at = -1;
  for (const marker of markers) {
    at = text.indexOf(marker, at + 1);
    if (at < 0) {
      failures.push(`${label}: missing or out of order ${marker}`);
      return;
    }
  }
};
const between = (text, start, end, label) => {
  const from = text.indexOf(start);
  if (from < 0) {
    failures.push(`${label}: missing ${start}`);
    return "";
  }
  const to = text.indexOf(end, from + start.length);
  if (to < 0) {
    failures.push(`${label}: missing ${end}`);
    return "";
  }
  return text.slice(from, to);
};

if (evidence.format !== "pages_event_delivery_profile_parity_source_v1") {
  failures.push(`evidence format mismatch: ${evidence.format}`);
}
if (evidence.status !== "pages_event_delivery_profile_parity_source_unvalidated") {
  failures.push(`evidence status mismatch: ${evidence.status}`);
}
if (!Array.isArray(evidence.execution) || evidence.execution.length !== 0) {
  failures.push("execution must remain empty");
}
for (const [key, value] of Object.entries(evidence.validation ?? {})) {
  if (value !== false) failures.push(`validation.${key} must remain false`);
}
for (const key of [
  "server_level_factory_harness_added",
  "full_platform_migrations_used",
  "production_build_event_runtime_used",
  "shared_cache_service_initialized_before_runtime",
  "outbox_profile_selected_through_settings",
  "outbox_application_transport_reliability_is_outbox",
  "outbox_profile_has_relay",
  "outbox_publish_persists_pending_before_rotation",
  "outbox_listener_is_silent_before_relay",
  "outbox_real_relay_used",
  "outbox_production_gate_rotates_before_listener_delivery",
  "outbox_rotation_precedes_durable_acknowledgement",
  "outbox_success_marks_row_dispatched",
  "outbox_listener_same_event_is_rotation_noop",
  "outbox_iggy_factory_branch_preserved_but_not_executed"
]) {
  if (evidence.source_contract?.[key] !== true) failures.push(`source_contract.${key} must be true`);
}
for (const key of [
  "production_pages_behavior_changed",
  "production_page_builder_behavior_changed",
  "production_event_factory_behavior_changed",
  "production_outbox_behavior_changed",
  "production_cache_policy_changed",
  "database_schema_changed",
  "public_route_changed",
  "dependencies_changed",
  "ffa_promoted",
  "fba_promoted"
]) {
  if (evidence.source_contract?.[key] !== false) failures.push(`source_contract.${key} must be false`);
}
if (
  evidence.harness?.path !== "apps/server/tests/pages_event_delivery_profiles_sqlite.rs" ||
  evidence.harness?.database !== "isolated SQLite with rustok_migrations::Migrator" ||
  JSON.stringify(evidence.harness?.profiles) !== JSON.stringify(["outbox"]) ||
  !Array.isArray(evidence.harness?.tests) ||
  !evidence.harness.tests.includes("outbox_profile_defers_rotation_and_listener_delivery_until_relay")
) {
  failures.push("event delivery profile harness registration is invalid");
}

for (const marker of [
  '#![cfg(feature = "mod-pages")]',
  "setup_test_db_with_migrations::<Migrator>()",
  "settings.events.delivery_profile = profile",
  "ctx.shared_insert(cache.clone())",
  "build_event_runtime(&ctx).await?",
  "ServerPagesCachePort::new(&self.cache)",
  "outbox_profile_delivers_to_module_listeners_without_rotating_pages_cache",
  "ReliabilityLevel::Outbox",
  "TryRecvError::Empty",
  "PageCacheGenerationSnapshot::default()",
  "page_published"
]) need(harness, marker, "profile harness");

const outboxTest = between(
  harness,
  "async fn outbox_profile_delivers_to_module_listeners_without_rotating_pages_cache()",
  "\n}",
  "outbox profile test",
);
for (const marker of [
  "ProfileFixture::build(EventDeliveryProfile::Outbox)",
  "ReliabilityLevel::Outbox",
  "SysEventStatus::Pending",
  "PageCacheGenerationSnapshot::default()",
  "listener.try_recv()",
  "TryRecvError::Empty",
  "relay.process_pending_once(Some(1)).await?",
  "SysEventStatus::Dispatched",
  "PageCacheGenerationSnapshot::default()"
]) need(outboxTest, marker, "outbox profile test");
ordered(outboxTest, [
  "dispatcher.start_with_contract_delivery()?",
  "fixture.runtime.transport.publish(envelope.clone()).await?",
  "SysEvents::find_by_id(envelope.id)",
  "SysEventStatus::Pending",
  "PageCacheGenerationSnapshot::default()",
  "listener.try_recv()",
  "relay.process_pending_once(Some(1)).await?",
  "let delivered = listener.try_recv()?",
  "PageCacheGenerationSnapshot::default()",
  "SysEventStatus::Dispatched"
], "outbox profile ordering");

ordered(eventsPreparation, [
  "EventDeliveryProfile::Outbox | EventDeliveryProfile::OutboxIggy => {",
  "prepare_sql(&request, stop, prepare_effects).await?",
  "let legacy = request.profile == EventDeliveryProfile::OutboxIggy;",
  "let transport = cancellable(stop, crate::outbox_database_transport(request.db)).await??;",
  "historical_local_drain: legacy",
  "historical_factory.historical_route(",
  "selected.validate(&identity, &request.relay_admission.policy)?;",
  ".local_relay(request.db, target, &request.relay_admission.policy)",
  "transport,",
], "Events-owned outbox relay target ordering");
const localRelay = read("crates/modules/rustok-outbox/src/ports.rs");
const localContract = read("crates/modules/rustok-outbox/ports/src/runtime_factory.rs");
need(localContract, 'LOCAL_OUTBOX_ROUTE: &str = "server-local"', "stable local delivery identity");
ordered(localRelay, ["let route = rustok_outbox_ports::LOCAL_OUTBOX_ROUTE;", "OutboxRelay::new(db.clone(), target)", ".with_delivery_route(route)"], "Outbox-owned local factory");
ordered(factory, [
  "TenantGenerationDeliveryGate::with_runtime_link",
  "if _historical_local_drain",
  "gate.with_pages_drain()",
], "legacy Pages cache drain");

ordered(gate, [
  "handler.handles(&envelope.event)",
  "handler.handle(&envelope).await?",
  "self.ensure_listener_ready(&ctx).await?",
  "self.inner.publish(envelope).await"
], "production Pages gate ordering");
ordered(port, [
  "serialize_event(request.event_id)",
  "is_duplicate(request.event_id)",
  "self.generations.bump(&namespace).await",
  "receipt.validate_for(&request)?",
  "successful_invalidations.observe(request.event_id)"
], "production Pages dedupe ordering");
const relayProcess = between(
  relay,
  "async fn process_claimed_event(&self, model: &entity::Model)",
  "fn decode_envelope(model: &entity::Model)",
  "outbox relay processing",
);
ordered(relayProcess, [
  "self.target.publish(envelope).await",
  "Ok(()) =>",
  "self.mark_dispatched(model, attempt_id).await?"
], "relay acknowledgement ordering");

if (failures.length) {
  console.error("[verify-pages-event-delivery-profile-parity] FAIL");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log("[verify-pages-event-delivery-profile-parity] PASS source_ready=true execution=pending");
