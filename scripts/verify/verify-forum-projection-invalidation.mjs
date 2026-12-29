#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { containsMarker } from "./lib/forum-source-verification.mjs";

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
  if (!containsMarker(source, marker)) failures.push(`${label}: missing ${marker}`);
}

function rejectMarker(source, marker, label) {
  if (source.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
}

const outboxBusPath = "crates/libs/rustok-outbox-storage/src/transactional.rs";
const eventBusPath = "crates/libs/rustok-core/src/events/transactional.rs";
const outboxTransportPath = "crates/libs/rustok-outbox-storage/src/transport.rs";
const helperPath = "crates/modules/rustok-forum/src/services/projection_invalidation.rs";
const servicesModPath = "crates/modules/rustok-forum/src/services/mod.rs";
const categoryProjectionPath = "crates/modules/rustok-forum/src/services/category.rs";
const categoryCommandPath = "crates/modules/rustok-forum/src/services/category_command.rs";
const categoryLifecyclePath = "crates/modules/rustok-forum/src/services/category_lifecycle.rs";
const categoryVisibilityPath = "crates/modules/rustok-forum/src/services/category_visibility.rs";
const categoryAudiencePath = "crates/modules/rustok-forum/src/services/category_audience_owner.rs";
const topicAudiencePath = "crates/modules/rustok-forum/src/services/topic_audience.rs";
const topicInlinePath = "crates/modules/rustok-forum/src/services/topic.rs";
const topicOwnerPath = "crates/modules/rustok-forum/src/services/topic_owner.rs";
const replyOwnerPath = "crates/modules/rustok-forum/src/services/reply_owner.rs";
const replyInlinePath = "crates/modules/rustok-forum/src/services/reply.rs";
const moderationOwnerPath = "crates/modules/rustok-forum/src/services/moderation_owner.rs";
const searchContractPath = "crates/modules/rustok-forum/contracts/forum-search-projection.json";
const contractPath = "crates/modules/rustok-forum/contracts/forum-projection-invalidation.json";
const visibilityBulkPath = "crates/modules/rustok-forum/contracts/forum-visibility-scoped-bulk-read.json";
const rebuildPath = "crates/modules/rustok-forum/contracts/forum-search-rebuild-scope-preservation.json";
const approvedReplyPath = "crates/modules/rustok-forum/contracts/forum-approved-reply-search.json";
const notePath = "crates/modules/rustok-forum/docs/forum-20bk-projection-invalidation.md";

const outboxBus = read(outboxBusPath);
const eventBus = read(eventBusPath);
const outboxTransport = read(outboxTransportPath);
const helper = read(helperPath);
const servicesMod = read(servicesModPath);
const categoryProjection = read(categoryProjectionPath);
const categoryCommand = read(categoryCommandPath);
const categoryLifecycle = read(categoryLifecyclePath);
const categoryVisibility = read(categoryVisibilityPath);
const categoryAudience = read(categoryAudiencePath);
const topicAudience = read(topicAudiencePath);
const topicInline = read(topicInlinePath);
const topicOwner = read(topicOwnerPath);
const replyOwner = read(replyOwnerPath);
const replyInline = read(replyInlinePath);
const moderationOwner = read(moderationOwnerPath);
const note = read(notePath);
let searchContract = null;
let contract = null;
let visibilityBulk = null;
let rebuild = null;
let approvedReply = null;
for (const [label, source, assign] of [
  [searchContractPath, read(searchContractPath), (value) => { searchContract = value; }],
  [contractPath, read(contractPath), (value) => { contract = value; }],
  [visibilityBulkPath, read(visibilityBulkPath), (value) => { visibilityBulk = value; }],
  [rebuildPath, read(rebuildPath), (value) => { rebuild = value; }],
  [approvedReplyPath, read(approvedReplyPath), (value) => { approvedReply = value; }],
]) {
  try {
    assign(JSON.parse(source));
  } catch (error) {
    failures.push(`${label}: invalid JSON: ${error.message}`);
  }
}

for (const marker of [
  "pub async fn publish_root_in_tx(",
  "TransactionalEventBus::build_envelope(tenant_id, actor_id, event)?",
  "OutboxTransport::write_envelope_in_tx",
]) {
  requireMarker(outboxBus, marker, outboxBusPath);
}
for (const marker of [
  "validate_event(&event)?",
  "EventEnvelope::new(tenant_id, actor_id, event)",
]) {
  requireMarker(eventBus, marker, eventBusPath);
}
for (const marker of [
  "pub(crate) async fn write_envelope_in_tx(",
  "Self::model_from_envelope(envelope, crate::database_now(txn).await?)?",
  "validate_registered_schema()",
  "pub(crate) async fn write_contract_envelope_in_tx(",
  "external domain code must publish through `TransactionalEventBus`",
]) {
  requireMarker(outboxTransport, marker, outboxTransportPath);
}
for (const forbidden of [
  "pub async fn write_envelope_in_tx(",
  "pub async fn write_contract_envelope_in_tx(",
]) {
  rejectMarker(outboxTransport, forbidden, outboxTransportPath);
}

for (const marker of [
  'FORUM_PROJECTION_SCOPE: &str = "forum"',
  'FORUM_CATEGORY_PROJECTION_TARGET: &str = "forum_category"',
  'FORUM_TOPIC_PROJECTION_TARGET: &str = "forum_topic"',
  "publish_in_tx_with_envelope_id",
  "DomainEvent::ReindexRequested",
  "DatabaseBackend::Postgres",
  ".validate()",
  "publish_forum_projection_scope_on_postgres_in_tx",
  "publish_forum_category_projection_in_tx",
  "publish_forum_topic_projection_in_tx",
]) {
  requireMarker(helper, marker, helperPath);
}
for (const forbidden of ["ForumProjectionInvalidated", "INSERT INTO sys_events", "EventEnvelope::new", "OutboxEventWriter"]) {
  rejectMarker(helper, forbidden, helperPath);
}

for (const [source, label, markers] of [
  [categoryProjection, categoryProjectionPath, [
    "pub(super) async fn create",
    "pub(super) async fn update",
    "publish_forum_projection_scope_on_postgres_in_tx",
  ]],
  [categoryCommand, categoryCommandPath, [
    "move_category",
    "reorder_siblings",
    "publish_forum_projection_scope_on_postgres_in_tx",
  ]],
  [categoryLifecycle, categoryLifecyclePath, [
    "archive_subtree_for_delete",
    "begin_storage_write(&self.db)",
    ".insert_on::<forum_category_lifecycle::Entity>(",
    ".filter(storage.predicate::<forum_category_lifecycle::Entity>())",
    "restore_subtree",
    "if !changed_category_ids.is_empty()",
    "publish_forum_projection_scope_on_postgres_in_tx",
  ]],
  [categoryVisibility, categoryVisibilityPath, [
    "SetForumCategoryVisibilityPolicyInput",
    "publish_forum_projection_scope_on_postgres_in_tx",
  ]],
  [categoryAudience, categoryAudiencePath, [
    "ForumCategoryAudiencePolicyOwnerService",
    "load_category_audience_policy",
    "publish_forum_projection_scope_on_postgres_in_tx",
  ]],
]) {
  for (const marker of markers) requireMarker(source, marker, label);
}

for (const marker of [
  "ForumTopicAudiencePolicyOwnerService",
  "load_policy_for_topic",
  "publish_forum_topic_projection_on_postgres_in_tx",
]) {
  requireMarker(topicAudience, marker, topicAudiencePath);
}
for (const marker of [
  "ForumTopicCreated",
  "publish_forum_category_projection_in_tx",
  "publish_forum_topic_projection_in_tx",
]) {
  requireMarker(topicInline, marker, topicInlinePath);
}
for (const marker of [
  "publish_forum_topic_projection_in_tx",
  "publish_forum_category_projection_in_tx",
  "topic.status != TopicStatus::Archived",
]) {
  requireMarker(topicOwner, marker, topicOwnerPath);
}
for (const marker of [
  "status == ReplyStatus::Approved",
  "publish_forum_category_projection_in_tx",
  "DomainEvent::ForumReplyStatusChanged",
]) {
  requireMarker(replyOwner, marker, replyOwnerPath);
}
requireMarker(
  replyInline,
  /publish_forum_topic_projection_in_tx\(\s*&self\.event_bus,\s*&txn,\s*crate::services::storage_scope\(tenant_id\)\?,\s*security\.user_id,\s*topic_id,?\s*\)/,
  replyInlinePath,
);
for (const marker of [
  "set_topic_locked",
  "mark_solution_with_optional_audience_context",
  "clear_solution_with_optional_audience_context",
  "publish_forum_topic_projection_in_tx",
  "changed_category_id",
  "publish_forum_category_projection_in_tx",
]) {
  requireMarker(moderationOwner, marker, moderationOwnerPath);
}

// Moderation is one owner behind one seam. The service used to be split into a private
// transactional owner plus a public facade and a `moderation_legacy` delegate; that split was retired,
// and the guard has to fail if either half is reintroduced, because a second constructible path is
// exactly the bypass this slice is about.
for (const marker of [
  "mod moderation_owner;",
  "pub mod moderation {",
  "pub use super::moderation_owner::ModerationService;",
  "pub use moderation::ModerationService;",
  "ForumCategoryAudiencePolicyOwnerService as ForumCategoryAudiencePolicyService",
  "ForumTopicAudiencePolicyOwnerService as ForumTopicAudiencePolicyService",
  "mod category;",
  "mod category_command;",
  "mod category_lifecycle;",
  "mod topic_audience;",
  "mod reply;",
  "mod topic;",
]) {
  requireMarker(servicesMod, marker, servicesModPath);
}
for (const forbidden of [
  "__ModerationServiceLegacyTarget",
  "mod moderation_legacy;",
  "mod moderation_public_owner;",
  "moderation_public_owner",
]) {
  rejectMarker(servicesMod, forbidden, servicesModPath);
}
for (const marker of [
  "pub struct ModerationService",
  "pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus)",
  "pub fn with_audience_facts(",
  "pub async fn pin_topic",
  "pub async fn lock_topic",
  "pub async fn mark_solution",
]) {
  requireMarker(moderationOwner, marker, moderationOwnerPath);
}
for (const forbidden of ["impl Deref", "pub struct ModerationPublicService", "pub struct ModerationLegacy"]) {
  rejectMarker(moderationOwner, forbidden, moderationOwnerPath);
}
rejectMarker(moderationOwner, "inner: super::moderation_owner::ModerationService", moderationOwnerPath);

for (const marker of [
  "index.reindex_requested",
  "owner transaction",
  "PostgreSQL-only",
  "validation only",
  "at-least-once",
  "Full Forum scope",
  "FORUM-20BL",
]) {
  requireMarker(note, marker, notePath);
}

if (contract) {
  if (contract.task !== "FORUM-20BK") failures.push(`${contractPath}: unexpected task`);
  if (contract.upstream_task !== "FORUM-20BJ") failures.push(`${contractPath}: unexpected upstream task`);
  if (contract.downstream_task !== "FORUM-20BP") failures.push(`${contractPath}: unexpected downstream task`);
  if (contract.root_event !== "rustok_events::DomainEvent::ReindexRequested") failures.push(`${contractPath}: root event drift`);
  for (const [key, expected] of Object.entries({
    event_type: "index.reindex_requested",
    outbox_transaction_api: outboxBusPath,
    outbox_storage_api: outboxTransportPath,
    owner_note: notePath,
  })) {
    if (contract[key] !== expected) failures.push(`${contractPath}: ${key} drift`);
  }
  if (contract.visibility_scoped_bulk_read_contract !== visibilityBulkPath) failures.push(`${contractPath}: visible bulk handoff drift`);
  if (contract.rebuild_scope_preservation_contract !== rebuildPath) failures.push(`${contractPath}: rebuild handoff drift`);
  if (contract.approved_reply_search_contract !== approvedReplyPath) failures.push(`${contractPath}: approved reply handoff drift`);
  if (contract.downstream_handoff?.visibility_completion_contract !== visibilityBulkPath) failures.push(`${contractPath}: visible bulk completion drift`);
  if (contract.downstream_handoff?.completion_contract !== rebuildPath) failures.push(`${contractPath}: historical rebuild completion drift`);
  if (contract.downstream_handoff?.reply_completion_contract !== approvedReplyPath) failures.push(`${contractPath}: reply completion drift`);
  for (const key of [
    "owner_transaction_required_on_postgresql",
    "postgresql_direct_owner_invalidations_persisted",
    "non_postgresql_direct_owner_invalidations_validation_only",
    "domain_event_validation_preserved",
    "registered_envelope_schema_validation_preserved_for_persisted_events",
    "canonical_sys_events_outbox_reused",
    "duplicate_invalidations_allowed",
    "consumer_operations_are_idempotent",
  ]) {
    if (contract.outbox_boundary?.[key] !== true) failures.push(`${contractPath}: outbox ${key} drift`);
  }
  for (const key of [
    "non_postgresql_search_projection_driver_supported",
    "new_root_domain_event_added",
    "new_event_schema_added",
    "new_reindex_target_string_added",
    "sql_trigger_event_envelope_copy_added",
    "second_database_connection_required",
  ]) {
    if (contract.outbox_boundary?.[key] !== false) failures.push(`${contractPath}: outbox ${key} must remain false`);
  }
  for (const section of [
    "forum_scope_invalidation",
    "category_target_invalidation",
    "topic_target_invalidation",
    "owner_sealing",
  ]) {
    if (!contract[section]) failures.push(`${contractPath}: missing ${section}`);
  }
  for (const key of [
    "reply_lifecycle_refreshes_topic_and_child_reply_scope",
    "reply_body_or_quote_edit_publishes_topic_target_in_owner_transaction",
    "topic_target_refresh_rebuilds_atomic_forum_scope",
  ]) {
    if (contract.topic_target_invalidation?.[key] !== true) failures.push(`${contractPath}: topic target ${key} drift`);
  }
  for (const [key, expected] of Object.entries({
    existing_reindex_target_strings_changed: false,
    search_ingestion_event_match_contract_changed: false,
    workspace_dependency_changed: false,
    cargo_lock_changed: false,
    migration_added: false,
    sqlite_forum_domain_fixtures_require_outbox_migration: false,
  })) {
    if (contract.compatibility?.[key] !== expected) failures.push(`${contractPath}: compatibility ${key} drift`);
  }
  if (contract.remaining_scope?.includes("decide whether approved public replies become separate Search documents under FORUM-23")) {
    failures.push(`${contractPath}: completed reply decision remains open`);
  }
}

if (searchContract) {
  if (searchContract.invalidation_contract !== contractPath) failures.push(`${searchContractPath}: invalidation handoff drift`);
  if (searchContract.visibility_scoped_bulk_read_contract !== visibilityBulkPath) failures.push(`${searchContractPath}: visible bulk handoff drift`);
  if (searchContract.rebuild_scope_preservation_contract !== rebuildPath) failures.push(`${searchContractPath}: rebuild handoff drift`);
  if (searchContract.approved_reply_search_contract !== approvedReplyPath) failures.push(`${searchContractPath}: approved reply handoff drift`);
  if (searchContract.ingestion_boundary?.completion_contract !== contractPath) failures.push(`${searchContractPath}: invalidation completion drift`);
  for (const key of [
    "automatic_category_policy_change_reindex_added",
    "automatic_topic_policy_change_reindex_added",
    "automatic_topic_content_translation_tag_solution_change_reindex_added",
    "automatic_category_content_translation_tree_change_reindex_added",
    "automatic_category_and_reply_count_reindex_added",
    "owner_transactional_outbox_delivery_added",
    "forum_reply_edit_publishes_topic_reindex",
    "reply_documents_projected",
  ]) {
    if (searchContract.ingestion_boundary?.[key] !== true) failures.push(`${searchContractPath}: ${key} handoff drift`);
  }
  if (searchContract.persistence_boundary?.full_search_rebuild_source_failure_keeps_previous_forum_scope !== true) failures.push(`${searchContractPath}: failed full rebuild must preserve Forum scope`);
  if (searchContract.persistence_boundary?.direct_search_rebuild_deletes_external_scopes !== false) failures.push(`${searchContractPath}: direct Search rebuild must not delete external scopes`);
  if (searchContract.persistence_boundary?.global_cross_source_atomicity_added !== false) failures.push(`${searchContractPath}: global atomicity must remain unclaimed`);
  if (searchContract.downstream_task !== "FORUM-20BP") failures.push(`${searchContractPath}: downstream task drift`);
}

for (const [label, value] of [
  [visibilityBulkPath, visibilityBulk],
  [rebuildPath, rebuild],
]) {
  if (!value) continue;
  if (value.downstream_task !== "FORUM-20BP") failures.push(`${label}: downstream task drift`);
  if (value.approved_reply_search_contract !== approvedReplyPath) failures.push(`${label}: approved reply handoff drift`);
}
if (rebuild) {
  if (rebuild.replacement_boundary?.failed_forum_rebuild_keeps_previous_forum_scope !== true) failures.push(`${rebuildPath}: failed Forum rebuild must preserve scope`);
  if (rebuild.replacement_boundary?.global_cross_source_atomicity_claimed !== false) failures.push(`${rebuildPath}: global atomicity must remain unclaimed`);
  if (rebuild.replacement_boundary?.forum_scope_delete_includes_approved_reply_documents !== true) failures.push(`${rebuildPath}: reply scope delete not recorded`);
}
if (approvedReply) {
  if (approvedReply.task !== "FORUM-20BO") failures.push(`${approvedReplyPath}: unexpected task`);
  if (approvedReply.persistence_boundary?.reply_edit_publishes_owner_transactional_topic_invalidation !== true) failures.push(`${approvedReplyPath}: reply edit invalidation drift`);
}

if (failures.length > 0) {
  console.error("forum projection invalidation verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("forum projection invalidation ownership verified");
