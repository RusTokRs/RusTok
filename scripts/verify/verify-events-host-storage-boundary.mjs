import { readFileSync, readdirSync, existsSync } from "node:fs";
import assert from "node:assert/strict";
import path from "node:path";

const root = "apps/server/src";
function* sources(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) yield* sources(file);
    else if (entry.name.endsWith(".rs")) yield file;
  }
}
const read = (file) => readFileSync(file, "utf8");
const host = read(root + "/services/iggy_connector_settings_service.rs");
for (const operation of ["configuration", "save", "resolved_config", "readiness_error"]) {
  assert(host.includes("EventsSettings::" + operation + "("), operation);
}
for (const file of sources(root)) {
  const source = read(file);
  assert(!/ExternalConnector\s*::\s*new\s*\(/.test(source), file + ": direct connector construction");
  assert(!/rustok_outbox\s*::\s*idempotency\b/.test(source), file + ": direct receipt backend");
  assert(!/table_name\s*=\s*"iggy_connector_settings"/.test(source), file + ": private storage entity");
}
assert(!existsSync(root + "/models/_entities/iggy_connector_settings.rs"));
const events = read("crates/modules/rustok-events-module/src/connector_settings.rs");
for (const marker of ["read_connector_settings(ctx.db)", "save_validated_connector_settings(ctx.db", "connector.connect(&config)", "connector.shutdown()"]) {
  assert(events.includes(marker), marker);
}
const storage = read("crates/modules/rustok-iggy-connector/src/settings_store.rs");
assert(storage.includes('table_name = "iggy_connector_settings"'));
assert(storage.includes(".update_columns(columns)"));
console.log("Events host connector storage and operation-receipt boundary verified");

const factory = read(root + "/services/event_transport_factory.rs").split("\n#[cfg(test)]\nfn transport_with_local_delivery(")[0];
const bootstrap = read(root + "/services/app_runtime.rs");
const control = read(root + "/services/event_delivery_settings_service.rs");
assert(!factory.includes("IggyConnectorInstalled"));
assert(!factory.includes("requires_iggy()"));
assert(!factory.includes("ReliabilityLevel::Streaming"));
assert(/EventModuleSelection::from_slugs\(\s*manifest.modules.keys\(\).cloned\(\),?\s*\)/.test(bootstrap));
assert(control.includes("rustok_events_module::delivery_configuration("));
assert(control.includes("rustok_events_module::save_profile("));
assert(!control.includes("verify_iggy_journal("));
const admission = read("crates/modules/rustok-events-module/src/backend_admission.rs");
assert(admission.includes('self.installed.contains("iggy_connector")'));
const publisher = read("crates/modules/rustok-events-module/src/publisher.rs");
const registry = publisher.split("pub async fn registry_database_transport(")[1].split("pub async fn outbox_database_transport(")[0];
const registryPrecheck = registry.indexOf("require_profile(desired)");
const registryResolve = registry.indexOf("database_transport(db).await?");
const registryPostcheck = registry.indexOf("require_resolved_writer(");
assert(registryPrecheck >= 0 && registryPrecheck < registryResolve && registryResolve < registryPostcheck);
const configPrecheck = events.indexOf("ctx.selection.require_profile(EventDeliveryProfile::Iggy)");
const configRead = events.indexOf("read_connector_settings(ctx.db)");
assert(configPrecheck >= 0 && configPrecheck < configRead);
console.log("Events owns installed-module and resolved-writer admission");

const lifecycle = read(root + "/services/app_lifecycle.rs");
const lifecycleOwner = read("crates/modules/rustok-events-module/src/worker_lifecycle.rs");
const startup = lifecycleOwner.split("pub async fn start_delivery_workers(")[1].split("pub fn requires_bootstrap_writer(")[0];
const publisherAdmission = startup.indexOf("prepare_publisher(host, required.publisher).await?");
const publisherRegistration = startup.indexOf("host.publish_started(worker)");
const consumerStart = startup.indexOf("config.start(host.stop_receiver()).await");
const consumerRegistration = startup.lastIndexOf("host.publish_started(worker)");
const relayStart = startup.indexOf("host.create_and_publish(");
assert(publisherAdmission >= 0 && publisherAdmission < publisherRegistration &&
  publisherRegistration < consumerStart && consumerStart < consumerRegistration && consumerRegistration < relayStart);
assert(lifecycle.includes("event_workers::worker_snapshots("));
assert(lifecycle.includes("event_workers::start_delivery_workers("));
assert(lifecycle.includes("event_workers::start_retention_workers("));
assert(lifecycle.includes("event_workers::drain_workers("));
const drain = lifecycle.indexOf("event_workers_drain,");
const dispatch = lifecycle.indexOf("module_event_dispatcher_drain.await");
const close = lifecycle.indexOf("event_runtime.shutdown_transport()");
assert(drain >= 0 && drain < dispatch && dispatch < close);
console.log("Events owns worker inventory, startup ordering and drain");
