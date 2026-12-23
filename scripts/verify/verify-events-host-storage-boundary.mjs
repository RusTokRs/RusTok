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
