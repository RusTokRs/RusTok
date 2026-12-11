#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const scriptPath = path.resolve("scripts/verify/verify-rbac-admin-boundary.mjs");

function writeFixtureFile(root, relativePath, content) {
  const filePath = path.join(root, relativePath);
  mkdirSync(path.dirname(filePath), { recursive: true });
  writeFileSync(filePath, content);
}

function withFixture(options = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-rbac-boundary-"));
  writeFixtureFile(root, "crates/modules/rustok-rbac/admin/src/lib.rs", `
mod core;
${options.includeApiModule ? "mod api;" : "mod transport;"}
mod ui;

pub use ui::leptos::RbacAdmin;
`);
  writeFixtureFile(root, "crates/modules/rustok-rbac/admin/src/core.rs", `
${options.includeLeptos ? "use leptos::prelude::*;" : ""}
pub(crate) struct RbacAdminOverviewViewModel;
pub(crate) fn build_rbac_admin_overview_view_model() -> RbacAdminOverviewViewModel { RbacAdminOverviewViewModel }
pub(crate) fn format_rbac_admin_bootstrap_error() -> String { String::new() }
#[cfg(test)]
mod tests {
    #[test]
    fn overview_view_model_formats_bootstrap_without_framework_runtime() {}
}
`);
  writeFixtureFile(root, "crates/modules/rustok-rbac/admin/src/ui/leptos.rs", `
use crate::core::{build_rbac_admin_overview_view_model, format_rbac_admin_bootstrap_error};
use crate::transport;

pub fn RbacAdmin() {
    let _ = build_rbac_admin_overview_view_model;
    let _ = format_rbac_admin_bootstrap_error;
    let _ = transport::fetch_bootstrap;
    let _ = transport::mutation_scope_for_selected_path;
    let _ = current_preview.get_untracked();
    ${options.missingRecoveryScope ? "" : "let _ = data.matches_catalog_scope(&scope, &tenant_slug);"}
    ${options.rawTransport ? "let _ = native_server_adapter::fetch_bootstrap_native;" : ""}
    ${options.rawApi ? "api::fetch_bootstrap().await;" : ""}
    ${options.serverInUi ? "#[server] async fn bad() {}" : ""}
}
`);
  const operations = [
    ["bootstrap", "fetch_bootstrap", "SafeToRetry", true, "RBAC_ADMIN_BOOTSTRAP_QUERY"],
    ["create_role", "create_role", "AtMostOnce", false, "CREATE_ROLE_MUTATION"],
    ["update_role", "update_role", "AtMostOnce", Boolean(options.mutationFallback), "UPDATE_ROLE_MUTATION"],
    ["delete_role", "delete_role", "AtMostOnce", false, "DELETE_ROLE_MUTATION"],
    ["assign_user_role", "assign_user_role", "AtMostOnce", false, "ASSIGN_USER_ROLE_MUTATION"],
  ];
  writeFixtureFile(root, "crates/modules/rustok-rbac/admin/src/transport/mod.rs", `
mod native_server_adapter;
mod graphql_adapter;
${operations.map(([operation, handler, safety, fallback]) => `
pub async fn ${handler}() -> UiTransportResult<()> {
    execute_transport_policy(
        "rbac.${operation}", selected_transport_path(),
        UiTransportRetrySafety::${safety}, ${fallback},
        ${handler}_native,
        || ${options.missingGraphql && operation === "delete_role" ? "missing()" : `graphql_adapter::${handler}()`},
    ).await
}`).join("\n")}
pub async fn refresh_role_catalog() -> UiTransportResult<()> {
    execute_transport_policy(
        "rbac.refresh_role_catalog", selected_transport_path(),
        UiTransportRetrySafety::SafeToRetry, ${Boolean(options.recoveryFallback)},
        fetch_bootstrap_native, || graphql_adapter::fetch_bootstrap(),
    ).await
}
${options.graphqlInTransport ? "fn graphql_fallback() {}" : ""}
${options.serverInFacade ? "#[server] async fn bad() {}" : ""}
`);
  writeFixtureFile(root, "crates/modules/rustok-rbac/admin/src/transport/graphql_adapter.rs",
    `fn execute_scoped_graphql_request() { scope.matches_graphql(); }
` +
    operations.map(([operation, handler, , , doc]) => operation === "bootstrap"
      ? `pub async fn ${handler}() { execute_graphql(${doc}).await; }`
      : `pub async fn ${handler}(scope: RbacMutationScope) {
          ${options.unscopedGraphql && operation === "create_role" ? "execute_graphql" : "execute_scoped_graphql_request"}(${doc}).await;
        }`
    ).join("\n"));
  writeFixtureFile(root, "crates/modules/rustok-rbac/admin/src/transport/documents.rs",
    operations.map(([, , , , doc]) => `pub const ${doc}: &str = "";`).join("\n"));
  writeFixtureFile(root, "crates/modules/rustok-rbac/admin/src/transport/native_server_adapter.rs", `
use leptos::prelude::*;
use rustok_api::infer_user_role_from_permissions;
#[server]
pub async fn fetch_bootstrap_native() -> Result<(), ServerFnError> {
  ${options.missingTenantPolicy ? "" : "provider.0.permission_availability(&tenant.id).await?;"}
  Ok(())
}
fn execute_scoped_owner_request() { scope.matches_native(tenant.id, auth.session_id); }
${operations.filter(([operation]) => operation !== "bootstrap").map(([, handler]) => `
#[server]
pub async fn ${handler}_native(scope: RbacMutationScope) {
  execute_scoped_owner_request(QUERY, variables, scope).await;
}
`).join("\n")}
`);
  writeFixtureFile(root, "crates/modules/rustok-rbac/docs/implementation-plan.md", "selected native/GraphQL\nverify-rbac-admin-boundary.mjs\n");
  writeFixtureFile(root, "docs/modules/registry.md", "verify-rbac-admin-boundary.mjs\n");
  writeFixtureFile(root, "apps/next-admin/packages/rbac/src/components/assign-role-dialog.tsx", "listAssignableUserRoles(targetId, options);");
  if (options.legacyApiFile) {
    writeFixtureFile(root, "crates/modules/rustok-rbac/admin/src/api.rs", "pub async fn fetch_bootstrap() {}\n");
  }
  return root;
}

function runVerifier(root) {
  return spawnSync("node", [scriptPath], {
    cwd: path.resolve("."),
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: "utf8",
  });
}

function expectFailure(options, pattern) {
  const root = withFixture(options);
  try {
    const result = runVerifier(root);
    assert.notEqual(result.status, 0, "Expected RBAC boundary fixture to fail");
    assert.match(result.stderr, pattern);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("RBAC admin boundary verifier passes canonical fixture", () => {
  const root = withFixture();
  try {
    const result = runVerifier(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.match(result.stdout, /RBAC admin boundary verification passed/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("RBAC admin boundary verifier rejects legacy api facade", () => {
  expectFailure({ legacyApiFile: true, includeApiModule: true }, /pre-FFA api facade must stay removed|must not wire the pre-FFA api facade/);
});

test("RBAC admin boundary verifier rejects Leptos-specific core", () => {
  expectFailure({ includeLeptos: true }, /core must stay Leptos\/server-function free/);
});

test("RBAC admin boundary verifier rejects raw transport calls from UI", () => {
  expectFailure({ rawTransport: true }, /UI adapter must not call raw\/pre-FFA transport/);
});

test("RBAC admin boundary verifier rejects package-local GraphQL fallback", () => {
  expectFailure({ graphqlInTransport: true }, /fallback must be owned by the shared transport policy/);
});

test("RBAC admin boundary verifier rejects server functions outside native adapter", () => {
  expectFailure({ serverInFacade: true }, /server-function endpoint belongs in native_server_adapter.rs/);
});

test("RBAC admin boundary verifier rejects fallback for role mutations", () => {
  expectFailure({ mutationFallback: true }, /update_role must use shared AtMostOnce policy with fallback=false/);
});

test("RBAC admin boundary verifier rejects a missing GraphQL mutation hook", () => {
  expectFailure({ missingGraphql: true }, /delete_role must wire the GraphQL adapter/);
});


test("RBAC admin boundary verifier rejects native bootstrap without shared tenant policy", () => {
  expectFailure({ missingTenantPolicy: true }, /native bootstrap must resolve the routed tenant/);
});

test("RBAC admin boundary verifier rejects direct GraphQL dispatch for role drafts", () => {
  expectFailure({ unscopedGraphql: true }, /create_role must check the draft scope before sending/);
});

test("RBAC verifier rejects a fallback for catalog reconciliation", () => {
  expectFailure({ recoveryFallback: true }, /catalog reconciliation must not fall back/);
});

test("RBAC verifier rejects catalog reconciliation without the original scope", () => {
  expectFailure({ missingRecoveryScope: true }, /reconciliation must verify the original role form scope/);
});
