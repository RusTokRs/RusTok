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
for (const marker of ["require_provider(ctx)?", "read_selected(provider.as_ref()).await?", "request.validate(&context)?", "provider.save(context, request.clone()).await?", "projection.validate(&request)?", ".probe_external(&config)"]) {
  assert(events.includes(marker), marker);
}
const storage = read("crates/modules/rustok-iggy-connector/src/settings_store.rs");
assert(storage.includes('table_name = "iggy_connector_settings"'));
assert(storage.includes(".update_columns(columns)"));
assert(storage.includes("connector.connect(config)"));
assert(storage.includes("connector.shutdown()"));
assert(storage.includes("LOCK TABLE iggy_connector_settings IN SHARE ROW EXCLUSIVE MODE NOWAIT"));
assert(storage.includes("projection.validate(&request)?"));
assert(storage.includes("before,"));
const settingsContract = read("crates/modules/rustok-iggy-connector/ports/src/settings.rs");
assert(settingsContract.includes("self.stored == preserved"));
assert(host.includes("NativeIggyConnectorSettings::new(ctx.db_clone())"));
assert(host.includes("settings_provider: ctx.shared_get"));
const productionEvents = events.split("#[cfg(test)]")[0];
assert(!productionEvents.includes("rustok_iggy_connector::"));
assert(!productionEvents.includes("ExternalConnector::new"));

console.log("Events host connector storage and operation-receipt boundary verified");

const factory = read(root + "/services/event_transport_factory.rs").split("\n#[cfg(test)]\nfn transport_with_local_delivery(")[0];
const bootstrap = read(root + "/services/app_runtime.rs");
const control = read(root + "/services/event_delivery_settings_service.rs");
assert(!factory.includes("IggyConnectorInstalled"));
assert(!factory.includes("requires_iggy()"));
assert(!factory.includes("ReliabilityLevel::Streaming"));
assert(bootstrap.includes("select_connector_settings(&runtime_ctx)"));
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
const configRead = events.indexOf("read_selected(provider.as_ref()).await?");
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

const transport = read("crates/modules/rustok-iggy/src/transport.rs");
const transportAdmission = transport.split("pub async fn new_with_cleanup_evidence(")[1].split("fn route_from_identity(")[0];
const topology = transportAdmission.indexOf(".ensure_topology(");
const identity = transportAdmission.indexOf(".verify_topology_identity()");
const compensate = transportAdmission.indexOf("settle_transport_admission(");
assert(topology >= 0 && topology < identity && identity < compensate);
assert(transportAdmission.includes("connector.shutdown()"));
const connector = read("crates/modules/rustok-iggy-connector/src/lib.rs");
assert(connector.includes("compensate_failed_connect(error, self.shutdown_locked()).await"));
const bundled = connector.split("impl IggyConnector for BundledConnector")[1].split("fn is_connected(&self)")[0];
const fence = bundled.indexOf("self.lifecycle.lock().await");
const processFence = bundled.indexOf("BUNDLED_STARTUP.lock().await");
const preflight = bundled.indexOf("Self::require_free_native_ports(config)?");
const spawn = bundled.indexOf("Self::start_process(&effective_config)?");
const wait = bundled.indexOf("self.wait_until_ready(&effective_config, &address)");
const admitted = bundled.indexOf("self.admitted.store(true, Ordering::Release)");
assert(fence >= 0 && fence < processFence && processFence < preflight && preflight < spawn && spawn < wait && wait < admitted);
const nativeWait = connector.split("async fn wait_until_ready(")[1].split("impl IggyConnector for BundledConnector")[0];
assert(nativeWait.indexOf("self.native_listener_ready(config.bundled.tcp_port)") < nativeWait.indexOf("self.external.connect(config)"));
assert(nativeWait.lastIndexOf("self.native_listener_ready(config.bundled.tcp_port)") > nativeWait.indexOf("self.external.connect(config)"));
assert(connector.includes("bundled_listener_identity_distinguishes_own_socket_from_unrelated_process"));
assert(connector.includes("bundled_startup_refuses_existing_tcp_or_http_listener_before_spawn"));
assert(connector.includes("ConnectorError::ConnectCleanup {"));
const ownerRuntime = read("crates/modules/rustok-events-module/src/event_runtime.rs");
assert(ownerRuntime.includes("IggyTransport::new_with_cleanup_evidence(config)"));
assert(ownerRuntime.includes("Self::InitializationCleanupFailed { primary, cleanup }"));
assert(ownerRuntime.includes("Self::InitializationCleanupTimedOut { primary }"));
assert(read("crates/modules/rustok-events-module/src/runtime_preparation.rs").includes("IggyTransportOpenError::InitializationCleanupFailed"));
console.log("Native startup compensation retains Events-visible close evidence");

const serverHealth = read(root + "/controllers/health.rs").split("\n#[cfg(test)]\nmod tests")[0];
const readiness = read("crates/modules/rustok-events-module/src/readiness.rs");
for (const marker of ["EventStorageReadiness::for_registry_writer(", "events.check(ctx.db()).await?", "module_readiness_contract(", ".delivery_lag_probe("]) {
  assert(serverHealth.includes(marker), marker);
}
for (const table of ["sys_events", "iggy_journal_checkpoint", "iggy_event_publications", "iggy_module_completions"]) {
  assert(!serverHealth.includes('"' + table + '"'), "host must not know Events schema: " + table);
  assert(readiness.includes('"' + table + '"'), "Events owner schema contract: " + table);
}
for (const worker of ["product_index_refresh_worker.rs", "forum_search_contract_consumer.rs", "social_graph_index_worker.rs"]) {
  const source = read(root + "/services/" + worker);
  assert(source.includes(".contract_consumer_source()"), worker + " must use Events capability admission");
  assert(!source.includes(".requires_iggy()"), worker + " chooses a backend in the host");
}
console.log("Events owns schema, module/lag diagnostics and persistent consumer source admission");


const inventory = read("crates/modules/rustok-events-module/src/subscription_inventory.rs");
assert(control.includes("rustok_events_module::compose_required_consumer_groups("));
for (const domain of ["mod-product", "mod-forum", "mod-social_graph", "PRODUCT_INDEX_REFRESH_CONSUMER_GROUP", "FORUM_SEARCH_CONTRACT_CONSUMER_GROUP", "SOCIAL_GRAPH_INDEX_CONSUMER_GROUP"]) {
  assert(!control.includes(domain), "host enumerates domain consumer group: " + domain);
}
assert(inventory.includes(".persistent_event_consumers()"));
assert(inventory.includes("selection.contains(owner)"));
assert(admission.includes("module_registry_contributes_an_external_owner_without_host_registration"));
const journal = read("crates/modules/rustok-iggy/src/postgres_journal.rs");
const retirement = journal.split("pub async fn prepare_retirement(")[1].split("pub async fn verify_installation_admission(")[0];
assert(retirement.indexOf("first_subscription_inventory(&self.db, route)") < retirement.indexOf("retirement_required_groups("));
assert(retirement.indexOf("retirement_required_groups(") < retirement.indexOf("verify_topic_drain("));
assert(retirement.indexOf("verify_topic_drain(") < retirement.indexOf("verify_first_subscription_inventory("));
console.log("Events owns generic subscription inventory; retirement retains persisted historical groups");
