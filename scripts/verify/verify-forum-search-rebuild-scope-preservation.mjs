#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";

const root = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(".");
const failures = [];

function read(relativePath) {
  const target = path.join(root, relativePath);
  if (!existsSync(target)) {
    failures.push(`${relativePath}: expected file is missing`);
    return "";
  }
  return readFileSync(target, "utf8");
}

function requireMarker(source, marker, label) {
  if (!source.includes(marker)) failures.push(`${label}: missing ${marker}`);
}

function rejectMarker(source, marker, label) {
  if (source.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
}

const activePath = "crates/modules/rustok-search/src/projector.rs";
// `projector_legacy.rs` was renamed to `projector_core.rs`: the code was always the
// current implementation, not a compatibility layer, and the old name kept being read
// as "the thing to delete". The guard now pins the real owner instead of the name.
const corePath = "crates/modules/rustok-search/src/projector_core.rs";
const libPath = "crates/modules/rustok-search/src/lib.rs";
const ingestionPath = "crates/modules/rustok-search/src/ingestion.rs";
// Blog, Pages and Docs are owner-produced documents stored by the neutral driver; the
// private `blog_projector.rs` is retired, so the Blog scope is pinned through the driver
// and through the ingestion path that reaches it.
const forumPath = "crates/modules/rustok-search/src/projection_driver.rs";
const blogOwnerPath =
  "crates/modules/rustok-blog/src/services/search_projection.rs";
const rustTestPath = "crates/modules/rustok-search/tests/search_scope_preservation_contract.rs";
const replyTestPath = "crates/modules/rustok-search/tests/forum_approved_reply_projection_contract.rs";
const contractPath = "crates/modules/rustok-forum/contracts/forum-search-rebuild-scope-preservation.json";
const searchContractPath = "crates/modules/rustok-forum/contracts/forum-search-projection.json";
const invalidationPath = "crates/modules/rustok-forum/contracts/forum-projection-invalidation.json";
const visibilityPath = "crates/modules/rustok-forum/contracts/forum-visibility-scoped-bulk-read.json";
const approvedReplyPath = "crates/modules/rustok-forum/contracts/forum-approved-reply-search.json";
const notePath = "crates/modules/rustok-forum/docs/forum-20bm-search-rebuild-scope-preservation.md";

const active = read(activePath);
const core = read(corePath);
const lib = read(libPath);
const ingestion = read(ingestionPath);
const blogOwner = read(blogOwnerPath);
const forum = read(forumPath);
const rustTest = read(rustTestPath);
const replyTest = read(replyTestPath);
const note = read(notePath);

let contract = null;
let searchContract = null;
let invalidation = null;
let visibility = null;
let approvedReply = null;
for (const [label, source, assign] of [
  [contractPath, read(contractPath), (value) => { contract = value; }],
  [searchContractPath, read(searchContractPath), (value) => { searchContract = value; }],
  [invalidationPath, read(invalidationPath), (value) => { invalidation = value; }],
  [visibilityPath, read(visibilityPath), (value) => { visibility = value; }],
  [approvedReplyPath, read(approvedReplyPath), (value) => { approvedReply = value; }],
]) {
  try {
    assign(JSON.parse(source));
  } catch (error) {
    failures.push(`${label}: invalid JSON: ${error.message}`);
  }
}

for (const marker of [
  "use crate::projector_core;",
  "const CORE_NODE_SCOPE_SQL",
  "const CORE_PRODUCT_SCOPE_SQL",
  "sd.document_key = CONCAT('node:'",
  "sd.document_key = CONCAT('product:'",
  "self.core.rebuild_content_scope(tenant_id).await",
  '"rebuild_tenant"',
]) {
  requireMarker(active, marker, activePath);
}
for (const forbidden of [
  "projector_legacy",
  "self.core.rebuild_product_scope",
  "self.core.rebuild_tenant_deleting_every_scope",
  '"DELETE FROM search_documents WHERE tenant_id = $1"',
]) {
  rejectMarker(active, forbidden, activePath);
}
for (const marker of [
  "pub struct SearchProjector",
  "pub async fn rebuild_tenant",
]) {
  requireMarker(core, marker, corePath);
}
// Every core deletion must check the stored projector identity as well as tenant.
requireMarker(core, "DELETE FROM search_documents sd WHERE sd.tenant_id = $1 AND {CORE_NODE_SCOPE_SQL}", corePath);
for (const forbidden of ["CORE_PRODUCT_SCOPE_SQL", "rebuild_product_scope", "upsert_product_documents_in"]) {
  rejectMarker(core, forbidden, corePath);
}
for (const [, statement] of core.matchAll(/format!\s*\(\s*(?:r#)?"(DELETE FROM search_documents[^"]*)"/g)) {
  if (!/\{CORE_NODE_SCOPE_SQL\}/.test(statement)) {
    failures.push(`${corePath}: tenant-wide delete without a core owner scope`);
  }
}
for (const marker of [
  "pub mod projector;",
  "pub use projector::{SearchNativeProjectionScopes, SearchProjector};",
]) {
  requireMarker(lib, marker, libPath);
}
rejectMarker(lib, "mod projector_legacy;", libPath);
rejectMarker(lib, "pub use projector_legacy", libPath);
rejectMarker(lib, "projector_legacy", libPath);

const rebuildSection = ingestion.split("async fn rebuild_tenant")[1] ?? "";
const rebuild = rebuildSection.split("async fn handle_reindex_request")[0] ?? "";
const coreIndex = rebuild.indexOf("self.projector.rebuild_tenant");
const ownersIndex = rebuild.indexOf(".owner_drivers()");
if (!(coreIndex >= 0 && ownersIndex > coreIndex)) {
  failures.push(
    `${ingestionPath}: the core scopes must rebuild before every owner source, because the ` +
      `core projector only replaces its own Content scope`,
  );
}
// Every owner source (Blog included) is reached through the neutral driver loop, never
// through a module-named writer in the ingestion path.
rejectMarker(ingestion, "blog_projector", ingestionPath);
const commerceLookup = ingestion.split("fn product_projection_driver(")[1]?.split("async fn")[0] ?? "";
requireMarker(commerceLookup, 'self.additional_drivers.get("commerce")', ingestionPath);
for (const marker of [".owner_drivers()", ".chain(self.additional_drivers.values())", "driver.rebuild_tenant(tenant_id).await?"]) {
  requireMarker(rebuild, marker, ingestionPath);
}
// The Blog scope replacement is the neutral driver's transaction (pinned below with the
// Forum markers); the Blog owner only decides which documents exist.
requireMarker(blogOwner, "load_post_tags_map(", blogOwnerPath);
for (const marker of [
  "let tx = self.begin_scope_transaction(tenant_id).await?",
  "self.create_stage(&tx).await?",
  "self.delete_scope(&tx, tenant_id).await?",
  "tx.commit().await.map_err(Error::Database)",
  "DELETE FROM search_documents sd WHERE sd.tenant_id = $1 AND sd.source_module = $2",
  "if self.source.refresh_scope(entity_type) == SearchProjectionRefreshScope::Tenant",
  "return self.rebuild_tenant(tenant_id).await",
]) {
  requireMarker(forum, marker, forumPath);
}
for (const marker of [
  "active_tenant_rebuild_preserves_external_scopes_and_eliminates_destructive_deletes",
  "full_ingestion_rebuild_keeps_source_order_and_atomic_external_replacements",
  "bootstrap_presence_check_ignores_external_only_documents",
  '.owner_drivers()',
]) {
  requireMarker(rustTest, marker, rustTestPath);
}
for (const marker of [
  "topic_refresh_rebuilds_child_scope",
  // The topic-owns-replies rule moved from the Search driver to the Forum owner.
  "fn refresh_scope(&self, entity_type: &str) -> SearchProjectionRefreshScope",
  "SearchProjectionRefreshScope::Tenant",
]) {
  requireMarker(replyTest, marker, replyTestPath);
}
for (const marker of [
  "FORUM-20BM",
  "source-scoped preservation",
  "not a new cross-source transaction",
  "documents remain",
  "Global all-source atomicity",
  "FORUM-20BN",
]) {
  requireMarker(note, marker, notePath);
}

if (contract) {
  if (contract.task !== "FORUM-20BM") failures.push(`${contractPath}: unexpected task`);
  if (contract.upstream_task !== "FORUM-20BL") failures.push(`${contractPath}: unexpected upstream task`);
  if (contract.downstream_task !== "FORUM-20BP") failures.push(`${contractPath}: unexpected downstream task`);
  if (contract.approved_reply_search_contract !== approvedReplyPath) failures.push(`${contractPath}: approved reply handoff drift`);
  for (const key of [
    "public_search_projector_is_scope_preserving_facade",
    "single_core_projector_owner",
  ]) {
    if (contract.ownership_boundary?.[key] !== true) failures.push(`${contractPath}: ownership ${key} drift`);
  }
  for (const key of [
    "core_projector_reexported_as_legacy",
    "active_tenant_rebuild_calls_legacy_all_tenant_delete",
    "core_rebuild_deletes_blog_scope",
    "core_rebuild_deletes_forum_scope",
    "core_rebuild_deletes_unknown_future_external_scope",
  ]) {
    if (contract.ownership_boundary?.[key] !== false) failures.push(`${contractPath}: ownership ${key} must remain false`);
  }
  for (const key of [
    "content_scope_replacement_transactional",
    "product_scope_replacement_transactional",
    "blog_scope_replacement_transactional",
    "forum_scope_replacement_uses_temporary_stage",
    "forum_scope_replacement_transactional",
    "forum_scope_delete_includes_approved_reply_documents",
    "forum_scope_stage_includes_approved_reply_documents",
    "failed_blog_rebuild_keeps_previous_blog_scope",
    "failed_forum_rebuild_keeps_previous_forum_scope",
    "later_source_failure_cannot_remove_untouched_external_scope",
    "earlier_successful_scope_may_commit_before_later_failure",
  ]) {
    if (contract.replacement_boundary?.[key] !== true) failures.push(`${contractPath}: replacement ${key} drift`);
  }
  for (const type of ["forum_category", "forum_topic", "forum_reply"]) {
    if (!contract.replacement_boundary?.forum_scope_entity_types?.includes(type)) {
      failures.push(`${contractPath}: Forum replacement scope missing ${type}`);
    }
  }
  for (const key of ["global_cross_source_transaction_added", "global_cross_source_atomicity_claimed"]) {
    if (contract.replacement_boundary?.[key] !== false) failures.push(`${contractPath}: replacement ${key} must remain false`);
  }
  if (contract.bootstrap_boundary?.external_only_documents_suppress_core_bootstrap !== false) {
    failures.push(`${contractPath}: external-only documents must not suppress core bootstrap`);
  }
  if (contract.downstream_handoff?.completion_contract !== approvedReplyPath) {
    failures.push(`${contractPath}: reply completion handoff drift`);
  }
  if (contract.remaining_scope?.includes("decide whether approved public replies become separate Search documents under FORUM-23")) {
    failures.push(`${contractPath}: completed reply decision remains open`);
  }
}

for (const [label, upstream] of [
  [searchContractPath, searchContract],
  [invalidationPath, invalidation],
  [visibilityPath, visibility],
]) {
  if (!upstream) continue;
  if (upstream.rebuild_scope_preservation_contract !== contractPath) {
    failures.push(`${label}: rebuild preservation contract handoff drift`);
  }
  if (upstream.approved_reply_search_contract !== approvedReplyPath) {
    failures.push(`${label}: approved reply contract handoff drift`);
  }
  if (upstream.downstream_task !== "FORUM-20BP") {
    failures.push(`${label}: downstream task must advance to FORUM-20BP`);
  }
}
if (searchContract) {
  if (searchContract.persistence_boundary?.full_search_rebuild_source_failure_keeps_previous_forum_scope !== true) failures.push(`${searchContractPath}: previous Forum scope must survive source failure`);
  if (searchContract.persistence_boundary?.direct_search_rebuild_deletes_external_scopes !== false) failures.push(`${searchContractPath}: direct Search rebuild must not delete external scopes`);
  if (searchContract.persistence_boundary?.global_cross_source_atomicity_added !== false) failures.push(`${searchContractPath}: global atomicity must remain unclaimed`);
  if (searchContract.persistence_boundary?.topic_refresh_rebuilds_atomic_forum_scope_with_child_replies !== true) failures.push(`${searchContractPath}: topic/reply atomic scope drift`);
}
if (approvedReply) {
  if (approvedReply.task !== "FORUM-20BO") failures.push(`${approvedReplyPath}: unexpected task`);
  if (approvedReply.persistence_boundary?.forum_scope_stage_includes_reply_documents !== true) failures.push(`${approvedReplyPath}: reply stage boundary drift`);
  if (approvedReply.persistence_boundary?.forum_scope_delete_includes_reply_documents !== true) failures.push(`${approvedReplyPath}: reply delete boundary drift`);
}

if (failures.length > 0) {
  console.error("forum Search rebuild scope preservation verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("forum Search rebuild scope preservation verified");
