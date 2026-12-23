#!/usr/bin/env node
// RusTok workflow admin FFA boundary guardrails.
// Fast source-level checks for the module-owned core/transport/ui split.

import { existsSync, readdirSync, readFileSync } from "node:fs";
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
  if (!existsSync(repoPath(relativePath))) {
    fail(description);
  }
}

function assertMissing(relativePath, description) {
  if (existsSync(repoPath(relativePath))) {
    fail(description);
  }
}

function assertContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (!found) {
    fail(description);
  }
}

function assertNotContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (found) {
    fail(description);
  }
}

function readCoreSources(coreDirPath) {
  const absoluteCoreDir = repoPath(coreDirPath);
  if (!existsSync(absoluteCoreDir)) {
    return "";
  }

  return readdirSync(absoluteCoreDir)
    .filter((entry) => entry.endsWith(".rs"))
    .map((entry) => readRepo(path.posix.join(coreDirPath, entry)))
    .join("\n");
}

function assertWorkflowAdminBoundary() {
  const libPath = "crates/modules/rustok-workflow/admin/src/lib.rs";
  const coreDirPath = "crates/modules/rustok-workflow/admin/src/core";
  const uiPath = "crates/modules/rustok-workflow/admin/src/ui/leptos.rs";
  const transportModPath = "crates/modules/rustok-workflow/admin/src/transport/mod.rs";
  const nativeAdapterPath = "crates/modules/rustok-workflow/admin/src/transport/native_server_adapter.rs";
  const graphqlAdapterPath = "crates/modules/rustok-workflow/admin/src/transport/graphql_adapter.rs";
  const cargoPath = "crates/modules/rustok-workflow/admin/Cargo.toml";

  for (const checkedPath of [
    libPath,
    `${coreDirPath}/mod.rs`,
    `${coreDirPath}/presentation.rs`,
    `${coreDirPath}/transport_context.rs`,
    `${coreDirPath}/error.rs`,
    uiPath,
    transportModPath,
    nativeAdapterPath,
    graphqlAdapterPath,
    cargoPath,
  ]) {
    assertExists(checkedPath, `${checkedPath}: expected workflow admin FFA boundary file`);
  }
  assertMissing(
    "crates/modules/rustok-workflow/admin/src/api.rs",
    "crates/modules/rustok-workflow/admin/src/api.rs: pre-FFA api facade must stay absent",
  );
  assertMissing(
    "crates/modules/rustok-workflow/admin/src/transport.rs",
    "crates/modules/rustok-workflow/admin/src/transport.rs: transport must remain split into transport/ adapters",
  );

  const lib = readRepo(libPath);
  const core = readCoreSources(coreDirPath);
  const ui = readRepo(uiPath);
  const transportMod = readRepo(transportModPath);
  const nativeAdapter = readRepo(nativeAdapterPath);
  const graphqlAdapter = readRepo(graphqlAdapterPath);
  const cargoToml = readRepo(cargoPath);

  assertContains(lib, "mod core;", `${libPath}: crate root must wire core`);
  assertContains(lib, "mod transport;", `${libPath}: crate root must wire transport facade`);
  assertContains(lib, "mod ui;", `${libPath}: crate root must wire UI adapters`);
  assertContains(lib, "pub use ui::leptos::WorkflowAdmin;", `${libPath}: crate root must re-export the Leptos adapter surface`);
  assertNotContains(lib, "mod api;", `${libPath}: crate root must not wire a pre-FFA api facade`);

  for (const marker of ["leptos::", "leptos_", "web_sys", "#[component]", "#[server", "LocalResource"] ) {
    assertNotContains(core, marker, `${coreDirPath}: core must stay Leptos/server-function free (${marker})`);
  }
  for (const marker of [
    "signal_request",
    "WorkflowAdminTransportContext",
    "workflow_error_view_model",
    "parse_wait",
  ]) {
    assertContains(core, marker, `${coreDirPath}: core must own workflow admin ${marker} policy`);
  }

  assertContains(ui, "use crate::transport;", `${uiPath}: Leptos adapter must call the module-owned transport facade`);
  assertContains(ui, "workflow_admin_transport_context", `${uiPath}: Leptos adapter must consume core-owned transport context`);
  assertContains(ui, "signal_request", `${uiPath}: Leptos adapter must consume core-owned signal command policy`);
  for (const marker of [
    "crate::api",
    /(^|[^A-Za-z0-9_])api::/,
    "graphql_adapter::",
    "native_server_adapter::",
    "rustok_graphql::",
    "execute_graphql",
    "#[server",
  ]) {
    assertNotContains(ui, marker, `${uiPath}: UI adapter must not call raw/pre-FFA transport (${marker})`);
  }

  assertContains(transportMod, "mod graphql_adapter;", `${transportModPath}: transport facade must wire GraphQL fallback adapter`);
  assertContains(transportMod, "mod native_server_adapter;", `${transportModPath}: transport facade must wire native server adapter`);
  assertContains(transportMod, "native_server_adapter::fetch_workflows_native", `${transportModPath}: facade must prefer native workflow list path`);
  assertContains(transportMod, "graphql_adapter::fetch_workflows", `${transportModPath}: facade must keep GraphQL workflow list fallback`);
  assertContains(transportMod, "WorkflowAdminTransportContext", `${transportModPath}: facade must accept core-owned context DTO`);
  assertContains(transportMod, "JournalRequest", `${transportModPath}: facade must accept journal request DTO`);
  assertNotContains(transportMod, "#[server", `${transportModPath}: server-function endpoints belong in native_server_adapter.rs`);
  assertNotContains(transportMod, "execute_graphql", `${transportModPath}: raw GraphQL execution belongs in graphql_adapter.rs`);

  assertContains(nativeAdapter, "#[server", `${nativeAdapterPath}: native adapter must contain server-function endpoints`);
  assertContains(nativeAdapter, "HostRuntimeContext", `${nativeAdapterPath}: native adapter must consume neutral host runtime context`);
  assertContains(nativeAdapter, "fetch_workflows_native", `${nativeAdapterPath}: native adapter must own workflow list endpoint`);
  assertNotContains(nativeAdapter, "execute_graphql", `${nativeAdapterPath}: native adapter must not own GraphQL fallback calls`);

  assertContains(graphqlAdapter, "rustok_graphql", `${graphqlAdapterPath}: GraphQL adapter must own GraphQL client dependency`);
  assertContains(graphqlAdapter, "fetch_workflows", `${graphqlAdapterPath}: GraphQL adapter must expose workflow list fallback`);
  assertContains(nativeAdapter, "journal_native", "Workflow must expose its journal");
  assertNotContains(graphqlAdapter, /workflowTemplates|createWorkflowFromTemplate|addWorkflowStep/, "Workflow must not absorb scenario authoring");
  const owner = "crates/modules/rustok-automation/admin";
  const authoring = readRepo(owner + "/src/transport/graphql_adapter.rs");
  assertContains(authoring, "workflowTemplates", "Automation must list templates");
  assertContains(authoring, "createWorkflowFromTemplate", "Automation must create template drafts");
  assertContains(authoring, "addWorkflowStep", "Automation must own the step editor");
  assertNotContains(readRepo(owner + "/Cargo.toml"), /rustok-workflow(?:\.workspace)?\s*=/, "Automation UI must not link the Workflow runtime");
  assertNotContains(readCoreSources(owner + "/src/core"), /leptos::|#\[server|#\[component/, "Automation core must stay Leptos/server-function free");
  assertContains(readRepo(owner + "/src/transport/native_server_adapter.rs"), "#[server", "Automation needs its native adapter");
  assertContains(readRepo(owner + "/src/transport/mod.rs"), "execute_selected_transport", "Automation must use selected transport");
  assertNotContains(readRepo(owner + "/src/ui/leptos.rs"), /native_server_adapter::|graphql_adapter::|rustok_graphql::/, "Automation UI must use the owner facade");
  assertNotContains(graphqlAdapter, "#[server", `${graphqlAdapterPath}: GraphQL adapter must not contain server-function endpoints`);
}

assertWorkflowAdminBoundary();

if (failures.length > 0) {
  console.error("workflow admin boundary verification failed:");
  for (const failure of failures) {
    console.error(`- ${failure}`);
  }
  process.exit(1);
}

console.log("workflow admin boundary verification passed");
