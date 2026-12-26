#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..", "..");
const files = {
  runtime: "crates/libs/rustok-api/src/runtime.rs",
  rollout: "crates/modules/rustok-page-builder/ports/src/rollout.rs",
  owner: "crates/modules/rustok-pages/src/graphql/builder_rollout.rs",
  adapter: "crates/modules/rustok-pages/admin/src/builder_rollout_settings.rs",
  builder: "crates/modules/rustok-pages/admin/src/builder.rs",
  composition: "crates/modules/rustok-pages/admin/src/composition.rs",
  adminMain: "apps/admin/src/main.rs",
  evidence: "crates/modules/rustok-pages/contracts/evidence/pages-tenant-rollout-settings-runtime-source.json",
  gate: "crates/modules/rustok-pages/contracts/evidence/pages-reference-consumer-gate-source.json",
};
const failures = [];
const absolute = (relativePath) => path.join(repoRoot, relativePath);
const read = (relativePath) => fs.readFileSync(absolute(relativePath), "utf8");
const need = (source, marker, label) => { if (!source.includes(marker)) failures.push(`${label}: missing ${marker}`); };
const forbid = (source, marker, label) => { if (source.includes(marker)) failures.push(`${label}: forbidden ${marker}`); };

for (const [label, relativePath] of Object.entries(files)) {
  if (!fs.existsSync(absolute(relativePath))) { failures.push(`${label}: missing ${relativePath}`); continue; }
  const stats = fs.lstatSync(absolute(relativePath));
  if (!stats.isFile() || stats.isSymbolicLink()) failures.push(`${label}: ${relativePath} must be a regular non-symlink file`);
}
if (failures.length) {
  console.error("[verify-pages-tenant-rollout-settings-runtime] FAIL");
  failures.forEach((failure) => console.error(`- ${failure}`));
  process.exit(Math.min(failures.length, 255));
}

const sources = Object.fromEntries(Object.entries(files).map(([label, relativePath]) => [label, read(relativePath)]));
const evidence = JSON.parse(sources.evidence);
const gate = JSON.parse(sources.gate);

for (const marker of [
  "pub async fn tenant_module_settings(",
  "tenant id from a trusted request context",
  "enabled = 1",
  "settings::text AS settings_json",
  "CAST(settings AS CHAR) AS settings_json",
  "serde_json::from_str(&encoded)",
]) need(sources.runtime, marker, "platform settings read seam");
for (const marker of ["INSERT ", "UPDATE ", "DELETE ", "ActiveModel"]) {
  const start = sources.runtime.indexOf("pub async fn tenant_module_settings(");
  const end = sources.runtime.indexOf("\n/// Immutable host configuration snapshot", start);
  const helper = start >= 0 && end > start ? sources.runtime.slice(start, end) : "";
  forbid(helper, marker, "platform settings helper must remain read-only");
}

for (const marker of [
  "pub fn from_module_settings(settings: &Value)",
  "flags.validate()?",
]) need(sources.rollout, marker, "shared rollout normalizer");
for (const marker of [
  "page_builder_rollout_snapshot",
  "auth.tenant_id != tenant.id",
  "Permission::PAGES_READ",
  "tenant_module_settings(db, tenant.id, MODULE_SLUG)",
  "BuilderCapabilityFlags::from_module_settings(&settings)",
]) need(sources.owner, marker, "Pages server rollout owner");

for (const marker of [
  "fetch_pages_builder_rollout_snapshot(",
  "PagesBuilderRolloutSnapshotError::TenantMismatch",
  "pages_editor_capabilities_for_rollout(",
]) need(sources.adapter, marker, "stateless admin rollout adapter");
for (const marker of ["HostRuntimeContext", "tenant_module_settings(", "leptos_axum::extract"])
  forbid(sources.adapter, marker, "admin rollout adapter must stay stateless");

need(sources.builder, "fetch_pages_builder_rollout_snapshot(", "SSR rollout binding");
// The Pages host needs its own store, renderer, port policies and permission mapping, so it
// composes through the configured entry point; the flags it passes are still the trusted rollout
// flags, which is the property this pin is about.
for (const marker of [
  "let effective_flags = trusted_rollout.effective_runtime_flags();",
  "compose_configured_fly_page_builder_handlers(",
  "effective_flags,",
  "PageBuilderCapabilityPortPolicies::default(),",
  "PageBuilderCapabilityAuthorizer::new(PageBuilderCapabilityPermissions {",
]) need(sources.builder, marker, "SSR rollout binding");
need(sources.composition, "fetch_pages_builder_rollout_snapshot(", "workspace rollout binding");
// The host evaluates the role policy and narrows it with the trusted rollout snapshot; the
// rollout adapter owns the narrowing, the host only supplies both inputs.
for (const marker of [
  "fetch_pages_builder_rollout_snapshot(",
  "pages_editor_capability_policy_from_effective(&verified_user.permissions).evaluate()",
  "pages_editor_capabilities_for_snapshot(role_capabilities, &rollout)",
  "dispatch_pages_browser_intent_with_sections(\n            snapshot,\n            envelope,\n            editor_capabilities,\n            section_blocks,",
  "fetch_module_navigation_slugs(",
  "PagesSectionBlockAdmission::from_enabled_modules(modules.iter().map(String::as_str))",
]) need(sources.adminMain, marker, "browser-intent rollout preflight");
need(
  sources.adapter,
  "pub fn pages_editor_capabilities_for_snapshot(",
  "stateless admin rollout adapter",
);

if (evidence.format !== "pages_tenant_rollout_settings_runtime_source_v1") failures.push(`evidence format drifted: ${evidence.format}`);
if (evidence.status !== "platform_read_seam_server_owner_graphql_and_all_pages_bindings_source_ready_runtime_evidence_pending") failures.push(`evidence status drifted: ${evidence.status}`);
for (const [key, expected] of Object.entries({
  trusted_tenant_id_must_be_supplied_by_server_owner: true,
  settings_mutation_added: false,
  parallel_settings_store_added: false,
  server_owner_graphql_snapshot_complete: true,
  shared_rollout_normalizer_complete: true,
  pages_consumer_binding_complete: true,
  pages_ui_provider_status_uses_server_owned_flags: true,
  pages_ssr_capability_dispatch_rereads_server_owned_flags: true,
  standalone_browser_intent_preflight_uses_server_owned_flags: true,
  browser_supplied_flags_accepted: false,
  pages_runtime_profile_matrix_evidence_retained: false,
  provider_health_observed: false,
  gate_accepted: false,
})) {
  if (evidence.source_contract?.[key] !== expected) failures.push(`evidence source_contract.${key} must be ${expected}`);
}
for (const [key, value] of Object.entries(evidence.validation ?? {})) if (value !== false) failures.push(`evidence validation.${key} must remain false`);

if (gate.accepted !== false) failures.push("Pages reference-consumer gate must remain unaccepted");
if (gate.current_boundary?.four_profile_runtime_matrix !== "harness_source_ready_maintainer_execution_pending") failures.push("four-profile runtime matrix harness must remain maintainer-execution pending");
if (gate.current_boundary?.provider_health !== "unobserved") failures.push("provider health must remain unobserved");

if (failures.length) {
  console.error("[verify-pages-tenant-rollout-settings-runtime] FAIL");
  failures.forEach((failure) => console.error(`- ${failure}`));
  process.exit(Math.min(failures.length, 255));
}
console.log("[verify-pages-tenant-rollout-settings-runtime] PASS owner=pages_graphql bindings=ui+ssr+browser_intent runtime_matrix_harness=maintainer_execution_pending");
