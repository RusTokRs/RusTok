import { readFileSync } from "node:fs";

const read = (path) => readFileSync(new URL("../../" + path, import.meta.url), "utf8");
function check(body, marker) {
  if (!body.includes(marker)) throw new Error("Missing Automation contract: " + marker);
}
const webhook = read("crates/modules/rustok-automation/src/webhook.rs");
const tenant = read("crates/modules/rustok-tenant/src/module.rs");
const condition = read("crates/modules/rustok-automation/src/steps/condition.rs");
const http = read("crates/modules/rustok-automation/src/steps/http.rs");
const manifest = read("crates/modules/rustok-automation/Cargo.toml");
for (const marker of ["shared_get::<TenantReadFactory<_>>()", ".with_deadline(", "tokio::time::timeout(", "include_inactive: false", "tenant.is_active", ".receive(tenant.id, &webhook_slug, &body, signature)", "signatures.next().is_some()"]) check(webhook, marker);
if (webhook.includes("in_process_tenant_storefront_ports") || webhook.includes("rustok_tenant::")) throw new Error("Webhook bypasses the portable installed Tenant owner binding");
check(read("crates/modules/rustok-tenant/ports/src/lib.rs"), "pub struct TenantReadFactory<C>");
check(manifest, "rustok-tenant-ports.workspace = true");
if (manifest.includes("rustok-tenant.workspace = true")) throw new Error("Automation must not depend on the Tenant owner runtime");
check(tenant, "extensions.insert(crate::TenantReadFactory");
for (const marker of ["actual.is_some_and", "equality requires value", "inequality requires value", "conflicting false policies"]) check(condition, marker);
for (const marker of ["redirect(reqwest::redirect::Policy::none())", ".no_proxy()", "builder.resolve(&target.host, target.address)", "is_public_ip(address.ip())", "timeout_secs must be 1 to 60", "http: request failed"]) check(http, marker);
if (http.includes('format!("http: request failed: {error}")')) throw new Error("HTTP error may expose credential-bearing URL");
check(manifest, "rustok-workflow-ports.workspace = true");
const ports = read("crates/modules/rustok-workflow/ports/src/lib.rs");
const bound = read("crates/modules/rustok-workflow/src/scenario.rs");
const engine = read("crates/modules/rustok-workflow/src/services/engine.rs");
const durable = read("crates/modules/rustok-workflow/src/services/continuation.rs");
const transform = read("crates/modules/rustok-automation/src/steps/transform.rs");
const graphql = read("crates/modules/rustok-automation/src/graphql.rs");
for (const provider of [condition, http, transform]) {
  check(provider, "fn validate_config(");
  check(provider, "parse_config(config)");
}
check(ports, "async fn validate_admission(");
check(bound, "self.step.validate_config(config)");
check(bound, "self.require_enabled(tenant).await?");
check(engine, "executor.validate_config(&step.config)?;");
check(engine, "executor.validate_admission(&step.config, tenant).await");
check(durable, "self.validate_provider_admission(step, tenant_id).await?");
const cron = engine.slice(engine.indexOf("async fn run_recorded_execution"));
if (cron.indexOf("validate_provider_admission(step, tenant_id)") < 0 ||
    cron.indexOf("validate_provider_admission(step, tenant_id)") > cron.indexOf("'steps: for step")) {
  throw new Error("Cron does not validate every provider before effects");
}
check(graphql, "ScenarioGenerator>()");
check(graphql, "require_modules_enabled(ctx, &[generator.owner()])");
if (graphql.includes("data_opt::<Arc<dyn crate::steps::alloy_script::ScriptRunner>>")) {
  throw new Error("Scenario generator bypasses module-owned registration");
}
console.log("Automation owner binding, signed ingress, provider admission and HTTP policy contracts passed");
