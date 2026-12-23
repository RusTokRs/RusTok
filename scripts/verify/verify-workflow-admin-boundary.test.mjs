#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const scriptPath = path.resolve("scripts/verify/verify-workflow-admin-boundary.mjs");

function writeFixtureFile(root, relativePath, content) {
  const filePath = path.join(root, relativePath);
  mkdirSync(path.dirname(filePath), { recursive: true });
  writeFileSync(filePath, content);
}

function libSource({ includeApiModule = false } = {}) {
  return `
mod core;
mod i18n;
mod model;
${includeApiModule ? "mod api;" : "mod transport;"}
mod ui;

pub use ui::leptos::WorkflowAdmin;
`;
}

function coreModSource({ includeLeptos = false } = {}) {
  return `
${includeLeptos ? "use leptos::prelude::*;" : ""}
pub struct WorkflowAdminTransportContext;
pub struct JournalRequest;
pub fn signal_request() {}
pub fn workflow_error_view_model() {}
pub fn parse_wait() {}
`;
}

function coreLeafSource() {
  return "pub fn marker() {}\n";
}

function uiSource({ rawAdapterCall = false } = {}) {
  return `
use crate::core::{signal_request, workflow_admin_transport_context};
use crate::transport;

pub fn WorkflowAdmin() {
    let _nav = signal_request;
    let _ctx = workflow_admin_transport_context;
    let _transport = transport::fetch_workflows;
    ${rawAdapterCall ? "let _raw = graphql_adapter::fetch_workflows;" : ""}
}
`;
}

function transportModSource({ includeServerEndpoint = false, includeRawGraphql = false } = {}) {
  return `
mod graphql_adapter;
mod native_server_adapter;

use crate::core::{WorkflowAdminTransportContext, JournalRequest};

pub async fn fetch_workflows(context: WorkflowAdminTransportContext) {
    native_server_adapter::fetch_workflows_native().await;
    graphql_adapter::fetch_workflows().await;
}

pub async fn journal(context: WorkflowAdminTransportContext, command: JournalRequest) {}
${includeServerEndpoint ? '#[server(prefix = "/api/fn", endpoint = "bad")] async fn bad() {}' : ""}
${includeRawGraphql ? "fn bad_graphql() { execute_graphql(); }" : ""}
`;
}

function nativeAdapterSource() {
  return `
struct HostRuntimeContext;
#[server(prefix = "/api/fn", endpoint = "workflow/list")]
pub(super) async fn fetch_workflows_native() { let _runtime = HostRuntimeContext; }
#[server(prefix = "/api/fn", endpoint = "workflow-admin/journal")]
pub(super) async fn journal_native() {}
`;
}

function cargoSource() {
  return `
[features]
ssr = ["leptos/ssr", "rustok-api/server"]

[dependencies]
rustok-api = { workspace = true, default-features = false }
`;
}

function graphqlAdapterSource({ includeServerEndpoint = false } = {}) {
  return `
use rustok_graphql::execute as execute_graphql;
pub async fn fetch_workflows() {}

${includeServerEndpoint ? '#[server(prefix = "/api/fn", endpoint = "bad")] async fn bad() {}' : ""}
`;
}

function withFixture(options = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-workflow-boundary-"));
  writeFixtureFile(root, "crates/modules/rustok-workflow/admin/src/lib.rs", libSource(options));
  writeFixtureFile(root, "crates/modules/rustok-workflow/admin/src/core/mod.rs", coreModSource(options));
  for (const leaf of ["presentation", "navigation", "transport_context", "error", "command"]) {
    writeFixtureFile(root, `crates/modules/rustok-workflow/admin/src/core/${leaf}.rs`, coreLeafSource());
  }
  writeFixtureFile(root, "crates/modules/rustok-workflow/admin/src/ui/leptos.rs", uiSource(options));
  writeFixtureFile(root, "crates/modules/rustok-workflow/admin/src/transport/mod.rs", transportModSource(options));
  writeFixtureFile(root, "crates/modules/rustok-workflow/admin/src/transport/native_server_adapter.rs", nativeAdapterSource());
  writeFixtureFile(root, "crates/modules/rustok-workflow/admin/src/transport/graphql_adapter.rs", graphqlAdapterSource(options));
  writeFixtureFile(root, "crates/modules/rustok-workflow/admin/Cargo.toml", cargoSource());
  if (options.includeLegacyApiFile) {
    writeFixtureFile(root, "crates/modules/rustok-workflow/admin/src/api.rs", "pub async fn fetch_workflows() {}");
  }
  if (options.includeLegacyTransportFile) {
    writeFixtureFile(root, "crates/modules/rustok-workflow/admin/src/transport.rs", "pub async fn fetch_workflows() {}");
  }
  const owner = "crates/modules/rustok-automation/admin";
  writeFixtureFile(root, owner + "/src/transport/graphql_adapter.rs", "workflowTemplates createWorkflowFromTemplate addWorkflowStep");
  writeFixtureFile(root, owner + "/src/transport/native_server_adapter.rs", "#[server]");
  writeFixtureFile(root, owner + "/src/transport/mod.rs", "execute_selected_transport");
  writeFixtureFile(root, owner + "/src/core/mod.rs", "pub struct Draft;");
  writeFixtureFile(root, owner + "/src/ui/leptos.rs", "transport::submit");
  writeFixtureFile(root, owner + "/Cargo.toml", options.foreignRuntime ? "rustok-workflow.workspace = true" : "");
  return root;
}

function runVerifier(root) {
  return spawnSync("node", [scriptPath], {
    cwd: path.resolve("."),
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: "utf8",
  });
}

test("workflow admin boundary verifier passes canonical fixture", () => {
  const root = withFixture();
  try {
    const result = runVerifier(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.match(result.stdout, /workflow admin boundary verification passed/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("workflow admin boundary verifier rejects legacy api facade", () => {
  const root = withFixture({ includeLegacyApiFile: true, includeApiModule: true });
  try {
    const result = runVerifier(root);
    assert.notEqual(result.status, 0, "Expected legacy api fixture to fail");
    assert.match(result.stderr, /pre-FFA api facade must stay absent|must not wire a pre-FFA api facade/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("workflow admin boundary verifier rejects raw adapter calls from UI", () => {
  const root = withFixture({ rawAdapterCall: true });
  try {
    const result = runVerifier(root);
    assert.notEqual(result.status, 0, "Expected raw UI adapter fixture to fail");
    assert.match(result.stderr, /UI adapter must not call raw\/pre-FFA transport/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("workflow admin boundary verifier rejects Leptos-specific core", () => {
  const root = withFixture({ includeLeptos: true });
  try {
    const result = runVerifier(root);
    assert.notEqual(result.status, 0, "Expected Leptos core fixture to fail");
    assert.match(result.stderr, /core must stay Leptos\/server-function free/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("workflow admin boundary verifier rejects server functions in transport facade", () => {
  const root = withFixture({ includeServerEndpoint: true });
  try {
    const result = runVerifier(root);
    assert.notEqual(result.status, 0, "Expected facade server-function fixture to fail");
    assert.match(result.stderr, /server-function endpoints belong in native_server_adapter\.rs/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("automation editor cannot reach the Workflow implementation directly", () => {
  const root = withFixture({ foreignRuntime: true });
  try {
    const result = runVerifier(root);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /must not link the Workflow runtime/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
