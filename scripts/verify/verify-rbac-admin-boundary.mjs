#!/usr/bin/env node
// RusTok RBAC admin FFA boundary guardrails.
// Fast source-level checks for the module-owned core/transport/ui split and
// the shared transport policy for native and GraphQL adapters.

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function repoPath(relativePath) {
  return path.join(repoRoot, relativePath);
}

function readRepo(relativePath) {
  return readFileSync(repoPath(relativePath), "utf8");
}

function fail(message) {
  failures.push(message);
}

function assertExists(relativePath, description) {
  if (!existsSync(repoPath(relativePath))) fail(description);
}

function assertMissing(relativePath, description) {
  if (existsSync(repoPath(relativePath))) fail(description);
}

function assertContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (!found) fail(description);
}

function assertNotContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (found) fail(description);
}

const libPath = "crates/modules/rustok-rbac/admin/src/lib.rs";
const corePath = "crates/modules/rustok-rbac/admin/src/core.rs";
const uiPath = "crates/modules/rustok-rbac/admin/src/ui/leptos.rs";
const transportModPath = "crates/modules/rustok-rbac/admin/src/transport/mod.rs";
const nativeAdapterPath = "crates/modules/rustok-rbac/admin/src/transport/native_server_adapter.rs";
const graphqlAdapterPath = "crates/modules/rustok-rbac/admin/src/transport/graphql_adapter.rs";
const documentsPath = "crates/modules/rustok-rbac/admin/src/transport/documents.rs";
const localPlanPath = "crates/modules/rustok-rbac/docs/implementation-plan.md";
const registryPath = "docs/modules/registry.md";

for (const filePath of [
  libPath,
  corePath,
  uiPath,
  transportModPath,
  nativeAdapterPath,
  graphqlAdapterPath,
  documentsPath,
  localPlanPath,
  registryPath,
]) {
  assertExists(filePath, `${filePath}: expected RBAC admin FFA boundary file`);
}
assertMissing(
  "crates/modules/rustok-rbac/admin/src/api.rs",
  "crates/modules/rustok-rbac/admin/src/api.rs: pre-FFA api facade must stay removed",
);

const lib = readRepo(libPath);
const core = readRepo(corePath);
const ui = readRepo(uiPath);
const transportMod = readRepo(transportModPath);
const nativeAdapter = readRepo(nativeAdapterPath);
const graphqlAdapter = readRepo(graphqlAdapterPath);
const documents = readRepo(documentsPath);
const localPlan = readRepo(localPlanPath);
const registry = readRepo(registryPath);

assertContains(lib, "mod core;", `${libPath}: crate root must wire core`);
assertContains(lib, "mod transport;", `${libPath}: crate root must wire transport facade`);
assertContains(lib, "mod ui;", `${libPath}: crate root must wire UI adapters`);
assertContains(lib, "pub use ui::leptos::RbacAdmin;", `${libPath}: crate root must re-export the Leptos adapter surface`);
assertNotContains(lib, "mod api;", `${libPath}: crate root must not wire the pre-FFA api facade`);

for (const marker of ["leptos::", "leptos_", "#[component]", "#[server]", "LocalResource"]) {
  assertNotContains(core, marker, `${corePath}: core must stay Leptos/server-function free (${marker})`);
}
assertContains(core, "RbacAdminOverviewViewModel", `${corePath}: core must own overview view-model policy`);
assertContains(core, "build_rbac_admin_overview_view_model", `${corePath}: core must own overview mapping`);
assertContains(core, "format_rbac_admin_bootstrap_error", `${corePath}: core must own bootstrap error formatting`);
assertContains(core, "overview_view_model_formats_bootstrap_without_framework_runtime", `${corePath}: core view-model must have framework-free unit coverage`);

assertContains(
  ui,
  /use crate::core::\{[\s\S]*build_rbac_admin_overview_view_model[\s\S]*format_rbac_admin_bootstrap_error[\s\S]*\};/,
  `${uiPath}: Leptos adapter must consume core helpers`,
);
assertContains(ui, "use crate::transport;", `${uiPath}: Leptos adapter must consume transport facade`);
assertContains(ui, "transport::fetch_bootstrap", `${uiPath}: Leptos adapter must call module-owned transport facade`);
for (const marker of ["mod api;", "crate::api", /(^|[^A-Za-z0-9_])api::/, "native_server_adapter::", "fetch_bootstrap_native", "#[server"]) {
  assertNotContains(ui, marker, `${uiPath}: UI adapter must not call raw/pre-FFA transport (${marker})`);
}

assertContains(transportMod, "mod native_server_adapter;", `${transportModPath}: transport facade must wire native adapter`);
assertContains(transportMod, "mod graphql_adapter;", `${transportModPath}: transport facade must wire GraphQL adapter`);
assertNotContains(transportMod, "#[server", `${transportModPath}: server-function endpoint belongs in native_server_adapter.rs`);
assertNotContains(transportMod, /\b(?:execute_with_fallback|graphql_fallback)\b/, `${transportModPath}: fallback must be owned by the shared transport policy`);

for (const [operation, handler, safety, fallback, document] of [
  ["bootstrap", "fetch_bootstrap", "SafeToRetry", true, "RBAC_ADMIN_BOOTSTRAP_QUERY"],
  ["create_role", "create_role", "AtMostOnce", false, "CREATE_ROLE_MUTATION"],
  ["update_role", "update_role", "AtMostOnce", false, "UPDATE_ROLE_MUTATION"],
  ["delete_role", "delete_role", "AtMostOnce", false, "DELETE_ROLE_MUTATION"],
  ["assign_user_role", "assign_user_role", "AtMostOnce", false, "ASSIGN_USER_ROLE_MUTATION"],
]) {
  const operationStart = transportMod.indexOf(`pub async fn ${handler}(`);
  const nextOperation = transportMod.indexOf("pub async fn ", operationStart + 1);
  const body = operationStart < 0 ? "" : transportMod.slice(operationStart, nextOperation < 0 ? undefined : nextOperation);
  assertContains(body, "-> UiTransportResult<", `${transportModPath}: ${handler} must expose the shared typed result`);
  assertContains(
    body,
    new RegExp(String.raw`execute_transport_policy\s*\(\s*"rbac[.]${operation}"\s*,\s*selected_transport_path\(\)\s*,\s*UiTransportRetrySafety::${safety}\s*,\s*${fallback}\s*,`),
    `${transportModPath}: ${handler} must use shared ${safety} policy with fallback=${fallback}`,
  );
  assertContains(body, `${handler}_native`, `${transportModPath}: ${handler} must wire the native adapter`);
  assertContains(body, `graphql_adapter::${handler}(`, `${transportModPath}: ${handler} must wire the GraphQL adapter`);
  assertContains(graphqlAdapter, `pub async fn ${handler}(`, `${graphqlAdapterPath}: expected ${handler} endpoint`);
  assertContains(graphqlAdapter, document, `${graphqlAdapterPath}: expected shared ${document}`);
  assertContains(documents, `const ${document}:`, `${documentsPath}: expected shared ${document}`);
  if (safety === "AtMostOnce") {
    const graphqlBody = graphqlAdapter.split(`pub async fn ${handler}(`)[1]?.split("pub async fn ")[0] ?? "";
    const nativeBody = nativeAdapter.split(`pub async fn ${handler}_native(`)[1]?.split("#[server")[0] ?? "";
    assertContains(graphqlBody, "scope: RbacMutationScope", `${graphqlAdapterPath}: ${handler} must require a draft scope`);
    assertContains(graphqlBody, "execute_scoped_graphql_request(", `${graphqlAdapterPath}: ${handler} must check the draft scope before sending`);
    assertContains(nativeBody, "scope: RbacMutationScope", `${nativeAdapterPath}: ${handler} must require a draft scope`);
    assertContains(nativeBody, /execute_scoped_owner_request\([\s\S]*?\bscope[\s,)]/, `${nativeAdapterPath}: ${handler} must forward the draft scope to owner dispatch`);
  }
}

const reconcile = transportMod.split("pub async fn refresh_role_catalog(")[1]?.split("pub async fn ")[0] ?? "";
assertContains(reconcile, /execute_transport_policy\(\s*"rbac.refresh_role_catalog",\s*selected_transport_path\(\),\s*UiTransportRetrySafety::SafeToRetry,\s*false,/, "RBAC catalog reconciliation must not fall back to another transport");
assertContains(ui, "data.matches_catalog_scope(&scope, &tenant_slug)", "Leptos reconciliation must verify the original role form scope before applying a catalog");

assertContains(nativeAdapter, "scope.matches_native(tenant.id, auth.session_id)", `${nativeAdapterPath}: owner dispatch must check the routed tenant and authenticated session`);
assertContains(graphqlAdapter, "scope.matches_graphql(", `${graphqlAdapterPath}: GraphQL dispatch must check the routed tenant and bearer session`);
assertContains(ui, "mutation_scope_for_selected_path", `${uiPath}: fallback bootstrap must not enable writes on another transport`);

assertContains(nativeAdapter, "#[server", `${nativeAdapterPath}: native adapter must contain server-function endpoint`);
assertContains(nativeAdapter, "fetch_bootstrap_native", `${nativeAdapterPath}: native adapter must own bootstrap server-function endpoint`);
assertContains(nativeAdapter, ".permission_availability(&tenant.id)", `${nativeAdapterPath}: native bootstrap must resolve the routed tenant through the shared policy provider`);
assertContains(nativeAdapter, "infer_user_role_from_permissions", `${nativeAdapterPath}: native adapter must derive role snapshot from auth permissions`);

assertContains(localPlan, "selected native/GraphQL", `${localPlanPath}: local plan must document selected native/GraphQL transport`);
assertContains(localPlan, "verify-rbac-admin-boundary.mjs", `${localPlanPath}: local plan must record fast boundary guardrail evidence`);
assertContains(registry, "verify-rbac-admin-boundary.mjs", `${registryPath}: central registry must record RBAC admin boundary guardrail`);

// The assignment picker must use target-bound choices, never the broad catalog.
const assignDialog = readRepo("apps/next-admin/packages/rbac/src/components/assign-role-dialog.tsx");
assertContains(assignDialog, "listAssignableUserRoles(targetId", "Next assignment must load choices for the selected user");
assertContains(readRepo("crates/modules/rustok-rbac/admin/src/ui/leptos.rs"), "current_preview.get_untracked()", "Leptos submission must check the current preview");

if (failures.length > 0) {
  console.error("RBAC admin boundary verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("RBAC admin boundary verification passed");
