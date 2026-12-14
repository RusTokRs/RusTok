#!/usr/bin/env node
// RusTok forum admin FFA boundary guardrails.
// Fast source-level checks for the module-owned core/transport/ui split.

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

function assertContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (!found) fail(description);
}

function assertNotContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (found) fail(description);
}

function sourceSection(source, startMarker, endMarker) {
  const start = source.indexOf(startMarker);
  if (start < 0) return "";
  const end = source.indexOf(endMarker, start + startMarker.length);
  return source.slice(start, end < 0 ? source.length : end);
}

const libPath = "crates/modules/rustok-forum/admin/src/lib.rs";
const corePath = "crates/modules/rustok-forum/admin/src/core.rs";
const modelPath = "crates/modules/rustok-forum/admin/src/model.rs";
const uiPath = "crates/modules/rustok-forum/admin/src/ui/leptos.rs";
const categoryDndPath = "crates/modules/rustok-forum/admin/src/ui/category_dnd.rs";
const i18nPath = "crates/modules/rustok-forum/admin/src/i18n.rs";
const transportPath = "crates/modules/rustok-forum/admin/src/transport.rs";
const legacyApiPath = "crates/modules/rustok-forum/admin/src/api.rs";
const graphqlAdapterPath = "crates/modules/rustok-forum/admin/src/transport/graphql_adapter.rs";
const categoryTreeGraphqlAdapterPath = "crates/modules/rustok-forum/admin/src/transport/category_tree_graphql_adapter.rs";
const implementationPlanPath = "crates/modules/rustok-forum/docs/implementation-plan.md";
const registryPath = "docs/modules/registry.md";
const packagePath = "package.json";
const verifierTestPath = "scripts/verify/verify-forum-admin-boundary.test.mjs";

for (const filePath of [
  libPath,
  corePath,
  modelPath,
  uiPath,
  categoryDndPath,
  i18nPath,
  transportPath,
  graphqlAdapterPath,
  categoryTreeGraphqlAdapterPath,
  implementationPlanPath,
  registryPath,
  packagePath,
  verifierTestPath,
]) {
  assertExists(filePath, `${filePath}: expected forum admin FFA boundary file`);
}
if (existsSync(repoPath(legacyApiPath))) {
  fail(`${legacyApiPath}: removed forum admin api.rs must stay absent`);
}

const lib = readRepo(libPath);
const core = readRepo(corePath);
const model = readRepo(modelPath);
const ui = readRepo(uiPath);
const categoryDnd = readRepo(categoryDndPath);
const i18n = readRepo(i18nPath);
const transport = readRepo(transportPath);
const graphqlAdapter = readRepo(graphqlAdapterPath);
const categoryTreeGraphqlAdapter = readRepo(categoryTreeGraphqlAdapterPath);
const implementationPlan = readRepo(implementationPlanPath);
const registry = readRepo(registryPath);
const packageJson = JSON.parse(readRepo(packagePath));
const verifierTest = readRepo(verifierTestPath);

assertContains(lib, "mod core;", `${libPath}: crate root must wire core`);
assertContains(lib, "mod transport;", `${libPath}: crate root must wire transport facade`);
assertContains(lib, "mod ui;", `${libPath}: crate root must wire UI adapters`);
assertContains(lib, /pub use ui::(?:leptos|root)::ForumAdmin;/, `${libPath}: crate root must re-export ForumAdmin`);
assertNotContains(lib, "mod api;", `${libPath}: crate root must not wire legacy api adapter`);

for (const marker of ["leptos::", "leptos_", "#[component]", "#[server", "LocalResource", "WriteSignal", "web_sys::"]) {
  assertNotContains(core, marker, `${corePath}: core must stay Leptos/server-function free (${marker})`);
}
for (const marker of [
  "CategoryFormSnapshot",
  "TopicFormSnapshot",
  "ForumAdminRouteQueryIntent",
  "ForumAdminDeleteOutcome",
  "forum_admin_delete_outcome",
  "forum_admin_busy_key",
  "ForumAdminBusySurface",
  "ForumAdminFormErrorLabels",
  "ForumAdminCategorySelectOption",
  "category_select_options",
  "forum_admin_topic_tag_count_label",
  "forum_admin_editing_thread_label",
  "forum_admin_position_value",
  "forum_admin_sidebar_category_class",
  "forum_admin_status_badge_class",
  "forum_admin_tag_chips",
  "forum_admin_title_envelope_view_model",
  "forum_admin_placeholder_policy",
  "forum_admin_seo_copy_labels",
  "forum_admin_form_error_message",
  "forum_admin_transport_error_message",
  "selected_category_filter_label",
  "forum_admin_collection_state",
  "category_card_view_model",
  "topic_card_view_model",
  "ForumAdminModeratorNotesLabels",
  "forum_admin_moderator_notes_copy_labels",
  "ForumAdminSidebarLabels",
  "forum_admin_sidebar_copy_labels",
  "ForumAdminMetricSurface",
  "forum_admin_metric_accent_class",
  "ForumAdminActionButtonKind",
  "forum_admin_action_button_class",
  "ForumAdminCategoryMatrixLabels",
  "forum_admin_category_matrix_labels",
  "ForumAdminCategoryFormLabels",
  "forum_admin_category_form_labels",
  "ForumAdminTopicStreamLabels",
  "forum_admin_topic_stream_labels",
  "ForumAdminTopicFormLabels",
  "forum_admin_topic_form_labels",
  "ForumAdminReplyPreviewLabels",
  "forum_admin_reply_preview_labels",
]) {
  assertContains(core, marker, `${corePath}: expected core-owned FFA helper ${marker}`);
}

for (const marker of [
  "CategoryTreeResponse",
  "into_flat_items",
  "CategoryDropPlacement",
  "CategoryMoveRequest",
  "category_drop_move_request",
]) {
  assertContains(model, marker, `${modelPath}: expected canonical category tree/drop model ${marker}`);
}
assertNotContains(model, "leptos::", `${modelPath}: category tree/drop planning must remain UI-framework free`);

assertContains(ui, "use crate::core::{", `${uiPath}: Leptos adapter must import core-owned helpers`);
assertContains(ui, "use crate::transport;", `${uiPath}: Leptos adapter must call the module-owned transport facade`);
assertContains(ui, "CategoryDndGrid", `${uiPath}: category admin must mount the owner-command DnD component`);
assertContains(ui, "transport::fetch_category_tree", `${uiPath}: category admin must load the canonical category tree`);
assertNotContains(ui, "transport::fetch_categories(token_value", `${uiPath}: category hierarchy must not be reconstructed from a second flat list contract`);
assertContains(ui, "forum_admin_category_matrix_labels", `${uiPath}: UI must consume core-owned category matrix labels`);
assertContains(ui, "forum_admin_category_form_labels", `${uiPath}: UI must consume core-owned category form labels`);
assertContains(ui, "forum_admin_topic_stream_labels", `${uiPath}: UI must consume core-owned topic stream labels`);
assertContains(ui, "forum_admin_topic_form_labels", `${uiPath}: UI must consume core-owned topic form labels`);
assertContains(ui, "forum_admin_reply_preview_labels", `${uiPath}: UI must consume core-owned reply preview labels`);
assertContains(ui, "forum_admin_busy_key", `${uiPath}: UI must consume core-owned busy-key construction`);
assertContains(ui, "forum_admin_form_error_message", `${uiPath}: UI must consume core-owned form error policy`);
assertContains(ui, "forum_admin_transport_error_message", `${uiPath}: UI must consume core-owned transport error formatting`);
assertContains(ui, "category_select_options", `${uiPath}: UI must consume core-owned category select options`);
assertContains(ui, "forum_admin_topic_tag_count_label", `${uiPath}: UI must consume core-owned tag count label policy`);
assertContains(ui, "forum_admin_editing_thread_label", `${uiPath}: UI must consume core-owned editing thread label policy`);
assertContains(ui, "forum_admin_position_value", `${uiPath}: UI must consume core-owned position parsing policy`);
assertContains(ui, "forum_admin_sidebar_category_class", `${uiPath}: UI must consume core-owned sidebar class policy`);
assertContains(ui, "forum_admin_status_badge_class", `${uiPath}: UI must consume core-owned status badge class policy`);
assertContains(ui, "forum_admin_tag_chips", `${uiPath}: UI must consume core-owned tag chip parsing policy`);
assertContains(ui, "forum_admin_title_envelope_view_model", `${uiPath}: UI must consume core-owned title envelope policy`);
assertContains(ui, "forum_admin_placeholder_policy", `${uiPath}: UI must consume core-owned placeholder policy`);
assertContains(ui, "forum_admin_seo_copy_labels", `${uiPath}: UI must consume core-owned SEO copy mapping`);
assertContains(ui, "forum_admin_delete_outcome", `${uiPath}: UI must consume core-owned delete outcome policy`);
assertContains(ui, "CategoryFormSnapshot", `${uiPath}: UI must consume core-owned category form snapshots`);
assertContains(ui, "TopicFormSnapshot", `${uiPath}: UI must consume core-owned topic form snapshots`);
assertContains(ui, "forum_admin_moderator_notes_copy_labels", `${uiPath}: UI must consume core-owned moderator notes copy policy`);
assertContains(ui, "forum_admin_sidebar_copy_labels", `${uiPath}: UI must consume core-owned sidebar copy policy`);
assertContains(ui, "forum_admin_metric_accent_class", `${uiPath}: UI must consume core-owned metric accent policy`);
assertContains(ui, "forum_admin_action_button_class", `${uiPath}: UI must consume core-owned action button style policy`);
for (const marker of ["crate::api", /(^|[^A-Za-z0-9_])api::/, "#[server", "ForumService"]) {
  assertNotContains(ui, marker, `${uiPath}: UI adapter must not call raw transport or services (${marker})`);
}
for (const rawBusyMarker of ["category:edit", "category:save", "category:delete", "topic:edit", "topic:save", "topic:delete"]) {
  assertNotContains(ui, rawBusyMarker, `${uiPath}: busy-key strings must stay in core helper (${rawBusyMarker})`);
}
for (const rawMetricColor of ["bg-sky-500", "bg-amber-500", "bg-emerald-500"]) {
  assertNotContains(ui, `accent_class="${rawMetricColor}"`, `${uiPath}: metric accent colors must stay in core policy (${rawMetricColor})`);
}
for (const rawActionButtonClass of [
  "rounded-full border border-border px-4 py-2 text-sm font-medium transition hover:bg-muted",
  "rounded-full border border-destructive/30 bg-destructive/10 px-4 py-2 text-sm font-medium text-destructive transition hover:bg-destructive/15",
]) {
  assertNotContains(ui, rawActionButtonClass, `${uiPath}: action button styles must stay in core policy (${rawActionButtonClass})`);
}
assertNotContains(ui, /format!\("\{\}: \{err\}"/, `${uiPath}: transport error message composition must stay in core helper`);
// Interpolated copy has to reach the panel through the core label policy and the crate i18n
// resolvers. A `t()` result handed to `String::replace` never binds its Fluent argument, so
// `fluent-bundle` records a reference error, the shared resolver reports the lookup as failed, and
// the caller literal renders in every locale - which also makes the catalog's plural variants dead
// code. The `*_template` fields are listed too: a label struct that carries an unresolved template
// looks like a configurable string but can only ever show English.
for (const marker of [
  '.replace("{count}"',
  '.replace("{value}"',
  '.replace("{category}"',
  '.replace("{slug}"',
  "topics_count_template",
  "replies_count_template",
  "icon_template",
  "thread_path_template",
  "shown_template",
]) {
  assertNotContains(ui, marker, `${uiPath}: interpolated admin copy must resolve through the core label policy (${marker})`);
  assertNotContains(categoryDnd, marker, `${categoryDndPath}: interpolated admin copy must resolve through the core label policy (${marker})`);
}
for (const marker of [
  "topics_count_template",
  "replies_count_template",
  "icon_template",
  "thread_path_template",
  "shown_template",
]) {
  assertNotContains(core, marker, `${corePath}: unresolved label templates must stay out of the admin view models (${marker})`);
}
for (const marker of [
  "forum_admin_count_label",
  "forum_admin_value_label",
  "forum_admin_thread_path_label",
  "forum_admin_reply_preview_shown_label",
]) {
  assertContains(core, marker, `${corePath}: expected core-owned FFA helper ${marker}`);
}
assertContains(ui, "forum_admin_reply_preview_shown_label", `${uiPath}: UI must consume core-owned reply preview count policy`);

// The resolvers are the only sanctioned way to bind catalog arguments. `verify-ui-i18n-keys.mjs`
// reads key literals out of `t`/`format` calls, not out of these wrappers, so the call shape and the
// catalog keys are pinned here. Numbers must stay numbers: a `usize` -> `i64` clamp would silently
// rewrite large counts.
for (const marker of [
  "pub fn count_message",
  'arguments.set("count", count)',
  "pub fn value_message",
  'arguments.set("value", value)',
  "pub fn thread_path_message",
  'arguments.set("category", category)',
  'arguments.set("slug", slug)',
]) {
  assertContains(i18n, marker, `${i18nPath}: expected bound-argument resolver shape ${marker}`);
}
for (const marker of ["i64::MAX", "as i64"]) {
  assertNotContains(i18n, marker, `${i18nPath}: counts must reach Fluent without a lossy clamp (${marker})`);
}
for (const marker of [
  "forum.topics.ready",
  "forum.topics.shown",
  "forum.render.topicsCount",
  "forum.render.repliesCount",
  "forum.render.icon",
  "forum.render.threadPath",
]) {
  assertContains(
    `${core}\n${i18n}`,
    marker,
    `${corePath}: interpolated admin key ${marker} must be resolved by core, not by a caller template`,
  );
}

for (const marker of [
  "category_drop_move_request",
  "CategoryDropPlacement::Before",
  "CategoryDropPlacement::Inside",
  "CategoryDropPlacement::RootEnd",
  "on:dragstart",
  "on:drop",
  "transport::move_category",
]) {
  assertContains(categoryDnd, marker, `${categoryDndPath}: expected owner-command drag-and-drop marker ${marker}`);
}
for (const marker of ["crate::api", "ForumService", "update_category("]) {
  assertNotContains(categoryDnd, marker, `${categoryDndPath}: DnD must not bypass the transport owner move command (${marker})`);
}

for (const marker of ["fetch_category_tree", "fetch_category", "create_category", "update_category", "move_category", "delete_category", "fetch_topics", "fetch_topic", "create_topic", "update_topic", "delete_topic", "fetch_replies"]) {
  assertContains(transport, marker, `${transportPath}: transport facade must expose ${marker}`);
}
assertContains(transport, "mod category_tree_graphql_adapter;", `${transportPath}: transport facade must wire canonical tree GraphQL adapter`);
assertContains(transport, "category_tree_graphql_adapter::fetch_category_tree", `${transportPath}: canonical tree must use GraphQL`);
assertContains(transport, "mod graphql_adapter;", `${transportPath}: transport facade must wire GraphQL adapter`);
assertContains(transport, "graphql_adapter::move_category", `${transportPath}: placement must use the GraphQL owner command`);
for (const marker of ["mod rest_adapter", "category_tree_rest_adapter", "rest_adapter::", "should_fallback_to_rest", "redact_rest_fallback"]) {
  assertNotContains(transport, marker, `${transportPath}: removed REST fallback must stay absent (${marker})`);
}
assertNotContains(transport, "pub async fn fetch_categories", `${transportPath}: removed flat category read must stay absent`);
assertNotContains(transport, "pub async fn reorder_category_siblings", `${transportPath}: unused sibling reorder facade must stay absent`);
assertNotContains(transport, "use crate::api", `${transportPath}: transport facade must not delegate to legacy api module`);

assertContains(categoryTreeGraphqlAdapter, "forumCategoryTree", `${categoryTreeGraphqlAdapterPath}: GraphQL adapter must query canonical category tree`);
assertContains(categoryTreeGraphqlAdapter, "MAX_CATEGORY_TREE_DEPTH", `${categoryTreeGraphqlAdapterPath}: GraphQL tree selection must cover owner depth bound`);
assertContains(categoryTreeGraphqlAdapter, "MAX_CATEGORY_TREE_NODES", `${categoryTreeGraphqlAdapterPath}: GraphQL tree must enforce the owner node bound`);
assertContains(categoryTreeGraphqlAdapter, "validate_category_tree(&tree)", `${categoryTreeGraphqlAdapterPath}: GraphQL tree must be validated before use`);
assertContains(categoryTreeGraphqlAdapter, "node.parent_id.as_deref()", `${categoryTreeGraphqlAdapterPath}: tree validation must verify parent edges`);
assertContains(categoryTreeGraphqlAdapter, "archived_at: archivedAt", `${categoryTreeGraphqlAdapterPath}: GraphQL tree must project lifecycle state`);
assertContains(graphqlAdapter, "moveForumCategory", `${graphqlAdapterPath}: GraphQL adapter must call moveForumCategory`);
assertNotContains(graphqlAdapter, "reorderForumCategorySiblings", `${graphqlAdapterPath}: unused sibling reorder operation must stay absent`);
const createCategoryInput = sourceSection(graphqlAdapter, "fn create_category_input(", "\nfn update_category_input(");
const updateCategoryInput = sourceSection(graphqlAdapter, "fn update_category_input(", "\nfn ");
assertContains(createCategoryInput, "position: Some(draft.position)", "initial category position must be part of the atomic create mutation");
assertNotContains(updateCategoryInput, "position: Some(draft.position)", "forum category metadata update must not replay a stale placement");

assertContains(implementationPlan, "verify-forum-admin-boundary.mjs", `${implementationPlanPath}: local plan must mention the forum fast boundary guardrail`);
assertContains(implementationPlan, "interactive drag-and-drop", `${implementationPlanPath}: canonical plan must record the DnD owner-command integration`);
assertContains(registry, "verify-forum-admin-boundary.mjs", `${registryPath}: central readiness board must mention the forum fast boundary guardrail`);
assertContains(registry, "forum-wave1-rollout-evidence.json", `${registryPath}: central readiness board must mention Wave 1 rollout evidence`);

const scripts = packageJson.scripts ?? {};
if (scripts["test:verify:forum:admin-boundary"] !== "node scripts/verify/verify-forum-admin-boundary.test.mjs") {
  fail(`${packagePath}: package scripts must expose forum boundary fixture tests`);
}
assertContains(
  scripts["test:verify:ffa:ui:migration"] ?? "",
  "npm run test:verify:forum:admin-boundary",
  `${packagePath}: aggregate FFA fixture tests must include forum boundary fixtures`,
);
for (const marker of [
  "passes canonical fixture",
  "rejects Leptos-specific core",
  "rejects raw api calls from UI",
  "rejects restored admin api module",
  "rejects raw busy-key strings from UI",
  "rejects flat category hierarchy reads",
  "rejects DnD generic update bypass",
  "rejects restored REST fallback",
  "rejects missing package fixture script",
]) {
  assertContains(verifierTest, marker, `${verifierTestPath}: expected fixture coverage marker ${marker}`);
}

if (failures.length > 0) {
  console.error("forum admin boundary verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("forum admin boundary verification passed");
