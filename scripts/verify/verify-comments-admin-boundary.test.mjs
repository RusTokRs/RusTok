#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const scriptPath = path.resolve("scripts/verify/verify-comments-admin-boundary.mjs");

function writeFixtureFile(root, relativePath, content) {
  const filePath = path.join(root, relativePath);
  mkdirSync(path.dirname(filePath), { recursive: true });
  writeFileSync(filePath, content);
}

function withFixture(options = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-comments-boundary-"));
  writeFixtureFile(root, "crates/modules/rustok-comments/admin/src/lib.rs", `
mod core;
${options.includeApiModule ? "mod api;" : "mod transport;"}
mod ui;

pub use ui::leptos::CommentsAdmin;
`);
  writeFixtureFile(root, "crates/modules/rustok-comments/admin/src/core.rs", `
${options.includeLeptos ? "use leptos::prelude::*;" : ""}
pub(crate) struct CommentThreadsRequest;
pub(crate) struct SetCommentStatusCommand;
use rustok_api::RichTextView;
pub(crate) struct CommentRowViewModel { pub body: RichTextView }
fn map_comment(comment: CommentRecord) -> CommentRowViewModel {
    CommentRowViewModel { body: comment.body.clone() }
}
pub(crate) const COMMENTS_ADMIN_THREAD_QUERY_KEY: &str = "thread_id";
pub(crate) const COMMENTS_ADMIN_LOCALE_QUERY_KEY: &str = "locale";
pub(crate) struct UiRouteQueryIntent;
pub(crate) fn comments_admin_select_thread_query_intent() -> UiRouteQueryIntent { UiRouteQueryIntent }
pub(crate) fn comments_admin_locale_query_intent() -> UiRouteQueryIntent { UiRouteQueryIntent }
`);
  writeFixtureFile(root, "crates/modules/rustok-comments/admin/src/ui/leptos.rs", `
use crate::core::{comments_admin_locale_query_intent, comments_admin_select_thread_query_intent};
use crate::transport;
use rustok_ui_leptos::RichTextHtml;

pub fn CommentsAdmin() {
    let _ = comments_admin_select_thread_query_intent;
    let _ = comments_admin_locale_query_intent;
    let _ = transport::fetch_threads;
    let _ = apply_query_intent;
    let _ = transport::set_thread_status;
    let _ = moderation_journal::retain;
    let _ = moderation_journal::clear;
    ${options.plainTextProjection ? "{comment_view_model.body};" : "<RichTextHtml view=comment_view_model.body content_locale=comment_view_model.effective_locale.clone() />;"}
    ${options.rawRoutePolicy ? 'let _ = AdminQueryKey::new("thread_id"); push_value("thread_id", "1");' : ""}
    ${options.rawTransport ? "let _ = native_server_adapter::fetch_threads;" : ""}
    ${options.rawApi ? "crate::api::fetch_threads().await;" : ""}
    ${options.serverInUi ? "#[server] async fn bad() {}" : ""}
}
fn apply_query_intent() {}
`);
  writeFixtureFile(root, "crates/modules/rustok-comments/admin/src/transport/mod.rs", `
pub(crate) mod native_server_adapter;
pub(crate) enum CommentsAdminTransportPath { NativeServerFunction }
pub(crate) const ACTIVE_TRANSPORT_PATH: CommentsAdminTransportPath = CommentsAdminTransportPath::NativeServerFunction;
pub async fn fetch_threads() {
    native_server_adapter::fetch_threads().await;
}
${options.graphqlInTransport ? "fn graphql_fallback() {}" : ""}
${options.serverInFacade ? "#[server] async fn bad() {}" : ""}
`);
  writeFixtureFile(root, "crates/modules/rustok-comments/admin/src/transport/native_server_adapter.rs", `
use leptos::prelude::*;
struct HostRuntimeContext;
struct CommentsService;
impl CommentsService { fn new() -> Self { Self } }
#[server]
pub async fn comments_threads_native() -> Result<(), ServerFnError> {
    let _runtime = HostRuntimeContext;
    let _ = CommentsService::new();
    Ok(())
}
#[server]
pub async fn comments_set_thread_status_native() -> Result<(), ServerFnError> {
    let runtime = HostRuntimeContext;
    ${options.directThreadWrite ? "let _ = CommentsService::new();" : 'let provider = runtime.shared_get::<Arc<dyn CommentsThreadPort>>().ok_or_else(|| ServerFnError::new("Comments owner provider unavailable"))?; let context = context.with_idempotency_key("thread"); provider.set_thread_status(context, id, request).await?; let _ = (MODERATION_STALE_REVISION, MODERATION_REJECTED);'}
    Ok(())
}
#[server]
pub async fn comments_set_comment_status_native() -> Result<(), ServerFnError> {
    let runtime = HostRuntimeContext;
    ${options.eventlessModeration ? "let _ = CommentsService::new();" : 'let provider = runtime.shared_get::<Arc<dyn CommentsThreadPort>>().ok_or_else(|| ServerFnError::new("Comments owner provider unavailable"))?; let context = context.with_idempotency_key("comment"); provider.set_comment_status(context, id, request).await?; let _ = MODERATION_REJECTED;'}
    Ok(())
}
pub async fn fetch_threads() { let _ = comments_threads_native; }
`);
  writeFixtureFile(root, "crates/modules/rustok-comments/admin/Cargo.toml", `
[features]
ssr = ["leptos/ssr", "rustok-api/server", "dep:rustok-comments", "rustok-comments/server"]

[dependencies]
rustok-api = { workspace = true, default-features = false }
rustok-ui-leptos.workspace = true
rustok-comments-ports.workspace = true
rustok-comments = { workspace = true, default-features = false, optional = true }
`);
  writeFixtureFile(root, "crates/modules/rustok-comments/docs/implementation-plan.md", `
native-only comments admin exception
Host-neutral native admin transport
HostRuntimeContext
UiRouteQueryIntent
verify-comments-admin-boundary.mjs
shared \`RichTextHtml\`
`);
  writeFixtureFile(root, "docs/modules/registry.md", "verify-comments-admin-boundary.mjs Comments moderation renders server-derived richtext through the shared `RichTextHtml` boundary\n");
  if (options.legacyApiFile) {
    writeFixtureFile(root, "crates/modules/rustok-comments/admin/src/api.rs", "pub async fn fetch_threads() {}\n");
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
    assert.notEqual(result.status, 0, "Expected comments boundary fixture to fail");
    assert.match(result.stderr, pattern);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("comments admin boundary verifier passes canonical fixture", () => {
  const root = withFixture();
  try {
    const result = runVerifier(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.match(result.stdout, /comments admin boundary verification passed/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("comments admin boundary verifier rejects legacy api facade", () => {
  expectFailure({ legacyApiFile: true, includeApiModule: true }, /pre-FFA api facade must stay removed|must not wire the pre-FFA api facade/);
});

test("comments admin boundary verifier rejects Leptos-specific core", () => {
  expectFailure({ includeLeptos: true }, /core must stay Leptos\/server-function free/);
});

test("comments admin boundary verifier rejects plain-text richtext rendering", () => {
  expectFailure({ plainTextProjection: true }, /must render the typed owner projection|must not collapse the projection into a text node/);
});

test("comments admin boundary verifier rejects UI-owned route policy", () => {
  expectFailure({ rawRoutePolicy: true }, /UI adapter must not own raw route\/transport policy/);
});

test("comments admin boundary verifier rejects raw transport calls from UI", () => {
  expectFailure({ rawTransport: true }, /UI adapter must not own raw route\/transport policy/);
});

test("comments admin boundary verifier rejects package-local GraphQL fallback", () => {
  expectFailure({ graphqlInTransport: true }, /must not invent a package-local GraphQL fallback/);
});

test("comments admin boundary verifier rejects server functions outside native adapter", () => {
  expectFailure({ serverInFacade: true }, /server-function endpoints belong in native_server_adapter.rs/);
});

test("comments admin boundary verifier rejects eventless moderation", () => {
  expectFailure({ eventlessModeration: true }, /comment moderation must/);
});

test("comments admin boundary verifier rejects direct thread writes", () => {
  expectFailure({ directThreadWrite: true }, /thread moderation must/);
});
