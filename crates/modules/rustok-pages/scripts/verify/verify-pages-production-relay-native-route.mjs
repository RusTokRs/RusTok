#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..", "..");
const read = (file) => fs.readFileSync(path.join(root, file), "utf8");
const evidence = JSON.parse(read("crates/modules/rustok-pages/contracts/evidence/pages-production-relay-native-route-source.json"));
const cargo = read("apps/server/Cargo.toml");
const harness = read("apps/server/tests/pages_production_relay_native_route_sqlite.rs");
const gate = read("apps/server/src/services/tenant_generation_delivery_gate.rs");
const port = read("apps/server/src/services/pages_cache_invalidation.rs");
const relay = read("crates/modules/rustok-outbox/src/relay.rs");
const adapter = read("crates/modules/rustok-pages/storefront/src/transport/native_server_adapter.rs");
const failures = [];

const need = (text, marker, label) => {
  if (!text.includes(marker)) failures.push(`${label}: missing ${marker}`);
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

if (evidence.format !== "pages_production_relay_native_route_source_v1") {
  failures.push(`evidence format mismatch: ${evidence.format}`);
}
if (evidence.status !== "pages_production_relay_native_route_source_unvalidated") {
  failures.push(`evidence status mismatch: ${evidence.status}`);
}
if (!Array.isArray(evidence.execution) || evidence.execution.length !== 0) {
  failures.push("execution must remain empty");
}
for (const value of Object.values(evidence.validation ?? {})) {
  if (value !== false) failures.push("all validation fields must remain false");
}
for (const key of [
  "real_reviewed_publish_used",
  "real_outbox_relay_used",
  "production_tenant_generation_delivery_gate_used",
  "normal_delivery_gate_selected_without_legacy_pages_drain",
  "real_server_pages_cache_port_used_by_route",
  "single_cache_service_owns_generations_and_values",
  "canonical_local_listener_readiness_used",
  "registered_leptos_server_function_used",
  "real_channel_module_admission_used",
  "durable_node_created_delivered_without_pages_rotation",
  "durable_node_updated_delivered_without_pages_rotation",
  "before_published_event_delivery_route_fills_current_artifact_key",
  "durable_node_published_delivered_without_pages_rotation",
  "public_artifact_reads_do_not_depend_on_generation_snapshot",
  "immutable_artifact_key_remains_physically_retained",
  "after_published_event_delivery_route_reuses_same_artifact_key",
  "warm_artifact_hits_without_another_put",
  "reviewed_published_landing_is_stable_across_delivery",
  "channel_visibility_rechecked_before_cache_read",
  "unpublish_rechecked_before_cache_read"
]) {
  if (evidence.source_contract?.[key] !== true) failures.push(`source_contract.${key} must be true`);
}
for (const key of [
  "production_pages_behavior_changed",
  "production_page_builder_behavior_changed",
  "production_outbox_behavior_changed",
  "production_cache_policy_changed",
  "production_database_schema_changed",
  "public_route_changed",
  "cross_process_exact_once_claimed",
  "tests_executed",
  "verifiers_executed",
  "cargo_executed",
  "sqlite_executed",
  "axum_executed",
  "leptos_server_function_executed",
  "postgres_executed",
  "browser_executed",
  "ffa_promoted",
  "fba_promoted"
]) {
  if (evidence.source_contract?.[key] !== false) failures.push(`source_contract.${key} must be false`);
}

need(cargo, 'rustok-pages-storefront = { path = "../../crates/modules/rustok-pages/storefront", default-features = false, features = ["ssr"] }', "server test dependency");
for (const marker of [
  "PageService::new",
  ".publish_reviewed(",
  "OutboxRelay::new",
  "TenantGenerationDeliveryGate::new",
  "start_tenant_cache_generation_listener",
  "ServerPagesCachePort::new(&cache)",
  "PagesCacheReadRuntime::new",
  "rustok_pages_storefront as _",
  "handle_server_fns_with_context",
  "TenantContextExtension(tenant.clone())",
  "ChannelContextExtension(channel.clone())",
  "ResolvedRequestLocale",
  "ChannelModule.migrations()",
  "before_delivery.generation_reads, 0",
  "warm.get_keys, vec![artifact_key.clone(); 2]",
  "warm.put_keys, vec![artifact_key.clone()]",
  "final_cache.generation_reads, 0",
  "DomainEvent::NodeCreated",
  "DomainEvent::NodeUpdated",
  "DomainEvent::NodePublished",
  "PAGES_STOREFRONT_CACHE_TTL_SECS"
]) need(harness, marker, "server integration harness");

ordered(harness, [
  "TenantGenerationDeliveryGate::new",
  "let before_published_delivery = call_storefront",
  "let after_relay = call_storefront",
  ".patch_metadata(",
  'assert!(hidden["selected_page"].is_null())',
  ".unpublish(",
  'assert!(unpublished["selected_page"].is_null())',
], "production native route owner reads");

need(gate, "pages_handler: None", "normal gate without legacy Pages drain");
ordered(gate, [
  "handler.handles(&envelope.event)",
  "handler.handle(&envelope).await?",
  "self.ensure_listener_ready(&ctx).await?",
  "self.inner.publish(envelope).await"
], "production gate ordering");
for (const marker of [
  "Weak<BoundedCacheEventDedupe>",
  "serialize_event(request.event_id)",
  "is_duplicate(request.event_id)",
  "successful_invalidations.observe(request.event_id)"
]) need(port, marker, "production Pages cache port");
ordered(relay, [
  "self.target.publish(envelope).await",
  "Ok(()) =>",
  "self.mark_dispatched(model, attempt_id).await?"
], "relay acknowledgement ordering");
ordered(adapter, [
  "pages_module_available_from_host(&runtime_ctx, tenant_id)",
    ".for_request_or_selected(",
  "get_public_by_slug_with_locale_fallback(",
  "load_public_bound_artifact_with_fallback(",
  "list_public_visible_with_locale_fallback("
], "registered native route ordering");

if (failures.length) {
  console.error("[verify-pages-production-relay-native-route] FAIL");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log("[verify-pages-production-relay-native-route] PASS source_ready=true execution=pending");
