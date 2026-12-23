#!/usr/bin/env node
// RusTok comments admin FFA boundary guardrails.
// Fast source-level checks for the module-owned core/transport/ui split and
// the documented native-only comments admin transport exception.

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

const libPath = "crates/modules/rustok-comments/admin/src/lib.rs";
const corePath = "crates/modules/rustok-comments/admin/src/core.rs";
const uiPath = "crates/modules/rustok-comments/admin/src/ui/leptos.rs";
const transportModPath = "crates/modules/rustok-comments/admin/src/transport/mod.rs";
const nativeAdapterPath = "crates/modules/rustok-comments/admin/src/transport/native_server_adapter.rs";
const cargoPath = "crates/modules/rustok-comments/admin/Cargo.toml";
const localPlanPath = "crates/modules/rustok-comments/docs/implementation-plan.md";
const registryPath = "docs/modules/registry.md";

for (const filePath of [
  libPath,
  corePath,
  uiPath,
  transportModPath,
  nativeAdapterPath,
  cargoPath,
  localPlanPath,
  registryPath,
]) {
  assertExists(filePath, `${filePath}: expected comments admin FFA boundary file`);
}
assertMissing(
  "crates/modules/rustok-comments/admin/src/api.rs",
  "crates/modules/rustok-comments/admin/src/api.rs: pre-FFA api facade must stay removed",
);

const lib = readRepo(libPath);
const core = readRepo(corePath);
const ui = readRepo(uiPath);
const transportMod = readRepo(transportModPath);
const nativeAdapter = readRepo(nativeAdapterPath);
const cargoToml = readRepo(cargoPath);
const localPlan = readRepo(localPlanPath);
const registry = readRepo(registryPath);

assertContains(lib, "mod core;", `${libPath}: crate root must wire core`);
assertContains(lib, "mod transport;", `${libPath}: crate root must wire transport facade`);
assertContains(lib, "mod ui;", `${libPath}: crate root must wire UI adapters`);
assertContains(lib, "pub use ui::leptos::CommentsAdmin;", `${libPath}: crate root must re-export the Leptos adapter surface`);
assertNotContains(lib, "mod api;", `${libPath}: crate root must not wire the pre-FFA api facade`);

for (const marker of ["leptos::", "leptos_", "#[component]", "#[server]", "LocalResource"]) {
  assertNotContains(core, marker, `${corePath}: core must stay Leptos/server-function free (${marker})`);
}
for (const marker of [
  "UiRouteQueryIntent",
  "comments_admin_select_thread_query_intent",
  "comments_admin_locale_query_intent",
  "COMMENTS_ADMIN_THREAD_QUERY_KEY",
  "COMMENTS_ADMIN_LOCALE_QUERY_KEY",
]) {
  assertContains(core, marker, `${corePath}: core must own comments admin route/query policy (${marker})`);
}
assertContains(core, "CommentThreadsRequest", `${corePath}: core must own thread-list request construction`);
assertContains(core, "SetCommentStatusCommand", `${corePath}: core must own comment-status command construction`);
assertContains(core, "use rustok_api::RichTextView;", `${corePath}: moderation view-model must keep the typed server projection`);
assertContains(core, "pub body: RichTextView", `${corePath}: moderation row must not collapse richtext to plain text`);
assertContains(core, "body: comment.body.clone()", `${corePath}: moderation row must preserve the owner projection`);

assertContains(ui, "use crate::core::", `${uiPath}: Leptos adapter must consume core helpers`);
assertContains(ui, "use crate::transport;", `${uiPath}: Leptos adapter must consume transport facade`);
assertContains(ui, "transport::fetch_threads", `${uiPath}: Leptos adapter must call module-owned transport facade`);
assertContains(ui, "apply_query_intent", `${uiPath}: Leptos adapter must apply prepared route-query writes`);
assertContains(ui, /use rustok_ui_leptos::(?:RichTextHtml|\{[^}]*\bRichTextHtml\b[^}]*\});/, `${uiPath}: moderation UI must use the shared server-projection renderer`);
assertContains(ui, "view=comment_view_model.body", `${uiPath}: moderation UI must render the typed owner projection`);
assertContains(ui, "content_locale=comment_view_model.effective_locale.clone()", `${uiPath}: moderation UI must render with the effective content locale`);
assertNotContains(ui, "{comment_view_model.body}", `${uiPath}: moderation UI must not collapse the projection into a text node`);
for (const marker of [
  "AdminQueryKey",
  "push_value(",
  "replace_value(",
  "clear_key(",
  "crate::api",
  /(^|[^A-Za-z0-9_])api::/,
  "native_server_adapter::",
  "#[server",
]) {
  assertNotContains(ui, marker, `${uiPath}: UI adapter must not own raw route/transport policy (${marker})`);
}

assertContains(transportMod, "pub(crate) mod native_server_adapter;", `${transportModPath}: transport facade must wire native adapter`);
assertContains(transportMod, "CommentsAdminTransportPath", `${transportModPath}: transport facade must document active transport path`);
assertContains(transportMod, "ACTIVE_TRANSPORT_PATH", `${transportModPath}: transport facade must expose the native-only path marker`);
assertContains(transportMod, "native_server_adapter::fetch_threads", `${transportModPath}: facade must call native thread list path`);
assertNotContains(transportMod, "#[server", `${transportModPath}: server-function endpoints belong in native_server_adapter.rs`);
assertNotContains(transportMod, "graphql", `${transportModPath}: comments admin must not invent a package-local GraphQL fallback`);

assertContains(nativeAdapter, "#[server", `${nativeAdapterPath}: native adapter must contain server-function endpoints`);
assertContains(nativeAdapter, "CommentsService::new", `${nativeAdapterPath}: native adapter must call CommentsService`);
assertContains(nativeAdapter, "HostRuntimeContext", `${nativeAdapterPath}: native adapter must consume neutral host runtime context`);
assertContains(nativeAdapter, "comments_threads_native", `${nativeAdapterPath}: native adapter must own thread list server function`);
assertContains(nativeAdapter, "comments_set_comment_status_native", `${nativeAdapterPath}: native adapter must own comment status server function`);
const threadStart = nativeAdapter.indexOf("async fn comments_set_thread_status_native(");
const moderationStart = nativeAdapter.indexOf("async fn comments_set_comment_status_native(");
const threadModeration = threadStart === -1 || moderationStart <= threadStart ? "" : nativeAdapter.slice(threadStart, moderationStart);
for (const marker of [".shared_get::<Arc<dyn CommentsThreadPort>>()", /provider\s*\.set_thread_status\(/, ".with_idempotency_key(", "MODERATION_STALE_REVISION", "MODERATION_REJECTED"]) {
  assertContains(threadModeration, marker, `${nativeAdapterPath}: thread moderation must use durable owner port (${marker})`);
}
assertNotContains(threadModeration, "CommentsService::", `${nativeAdapterPath}: thread moderation must not bypass owner receipts`);
assertContains(ui, "transport::set_thread_status", `${uiPath}: thread moderation must use facade`);
const moderation = moderationStart === -1 ? "" : nativeAdapter.slice(moderationStart);
assertContains(moderation, ".shared_get::<Arc<dyn CommentsThreadPort>>()", `${nativeAdapterPath}: comment moderation must require the host owner port`);
assertContains(moderation, ".with_idempotency_key(", `${nativeAdapterPath}: comment moderation must bind the retained command ID`);
assertContains(moderation, "MODERATION_REJECTED", `${nativeAdapterPath}: only a confirmed owner rejection is terminal`);
assertNotContains(moderation, "CommentsService::", `${nativeAdapterPath}: comment moderation must not bypass owner receipts`);
assertContains(moderation, "Comments owner provider unavailable", `${nativeAdapterPath}: missing provider must fail closed`);
assertContains(ui, "moderation_journal::retain", `${uiPath}: retain exact decision before dispatch`);
assertContains(ui, "moderation_journal::clear", `${uiPath}: clear only acknowledged decision`);
assertContains(cargoToml, "rustok-comments-ports.workspace = true", `${cargoPath}: Comments admin must depend on the portable DTO contract`);
assertContains(cargoToml, /rustok-comments\s*=\s*\{[^}]*optional\s*=\s*true[^}]*\}/, `${cargoPath}: Comments owner runtime must be optional outside SSR`);
assertContains(cargoToml, /ssr\s*=\s*\[[^\]]*"dep:rustok-comments"[^\]]*"rustok-comments\/server"[^\]]*\]/s, `${cargoPath}: native owner runtime is selected only by SSR`);
assertContains(cargoToml, "rustok-ui-leptos.workspace = true", `${cargoPath}: comments admin must depend on the shared Leptos richtext view boundary`);

assertContains(localPlan, "native-only comments admin exception", `${localPlanPath}: local plan must document native-only exception`);
assertContains(localPlan, "HostRuntimeContext", `${localPlanPath}: local plan must record host-neutral native transport evidence`);
assertContains(localPlan, "UiRouteQueryIntent", `${localPlanPath}: local plan must document shared route-query contract`);
assertContains(localPlan, "verify-comments-admin-boundary.mjs", `${localPlanPath}: local plan must record fast boundary guardrail evidence`);
assertContains(localPlan, "shared `RichTextHtml`", `${localPlanPath}: local plan must record typed moderation rendering`);
assertContains(registry, "verify-comments-admin-boundary.mjs", `${registryPath}: central registry must record comments admin boundary guardrail`);
assertContains(registry, "Comments moderation renders server-derived richtext through the shared `RichTextHtml` boundary", `${registryPath}: central registry must record comments richtext read parity`);

if (failures.length > 0) {
  console.error("comments admin boundary verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("comments admin boundary verification passed");
