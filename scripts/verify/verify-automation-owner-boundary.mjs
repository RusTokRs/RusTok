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
for (const marker of ["shared_get::<TenantReadFactory>()", ".with_deadline(", "include_inactive: false", "tenant.is_active", ".receive(tenant.id, &webhook_slug, &body, signature)", "signatures.next().is_some()"]) check(webhook, marker);
if (webhook.includes("in_process_tenant_storefront_ports")) throw new Error("Webhook bypasses installed Tenant owner binding");
check(tenant, "extensions.insert(crate::TenantReadFactory");
for (const marker of ["actual.is_some_and", "equality requires value", "inequality requires value", "conflicting false policies"]) check(condition, marker);
for (const marker of ["redirect(reqwest::redirect::Policy::none())", ".no_proxy()", "builder.resolve(&target.host, target.address)", "is_public_ip(address.ip())", "timeout_secs must be 1 to 60", "http: request failed"]) check(http, marker);
if (http.includes('format!("http: request failed: {error}")')) throw new Error("HTTP error may expose credential-bearing URL");
check(manifest, "rustok-workflow-ports.workspace = true");
console.log("Automation owner binding, signed ingress, condition and HTTP policy contracts passed");
