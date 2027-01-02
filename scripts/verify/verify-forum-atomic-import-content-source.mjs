#!/usr/bin/env node

import fs from "node:fs";

function read(path) {
  return fs.readFileSync(path, "utf8");
}

// Collect every drift instead of aborting on the first one: a guard that throws hides the rest of
// the contract behind whichever marker happened to move first.
const failures = [];

function need(text, marker, label) {
  if (!text.includes(marker)) failures.push(`${label}: missing ${marker}`);
}

function forbid(text, marker, label) {
  if (text.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
}

const files = {
  services: "crates/modules/rustok-forum/src/services/mod.rs",
  categoryImport: "crates/modules/rustok-forum/src/services/category.rs",
  topicImport: "crates/modules/rustok-forum/src/services/topic.rs",
  replyImport: "crates/modules/rustok-forum/src/services/reply_owner.rs",
  importWrite: "crates/modules/rustok-forum/src/services/import_write.rs",

};

const source = Object.fromEntries(
  Object.entries(files).map(([key, path]) => [key, read(path)]),
);

for (const marker of [
  "mod category;",
  'mod import_write',
  "mod reply_owner;",
  "mod topic;",
  'ForumImportWriteResult, ForumImportWriteService, MAX_FORUM_IMPORT_APPLY_RECORDS_PER_BATCH',
]) need(source.services, marker, "FORUM-34O service wiring");

for (const marker of [
  "pub const MAX_FORUM_IMPORT_APPLY_RECORDS_PER_BATCH: usize =",
  "pub struct ForumImportWriteResult",
  "pub struct ForumImportWriteService",
  "pub async fn apply_prepared_batch(",
  "PermissionScope::All",
  "Action::Manage",
  "normalize_locale_code(&batch.writes.locale)",
  "FORUM_IMPORT_SOURCE_NODEBB",
  "ForumImportEntityKind::Category",
  "ForumImportEntityKind::Topic",
  "ForumImportEntityKind::Post",
  "ForumImportEntityKind::User",
  "ForumImportRelationEventMode::SuppressAddedTargetEvents",
  "ForumImportRelationEventMode::EmitAddedTargetEvents",
  "ordered_category_indices",
  "ordered_reply_indices",
  "ensure_target_ids_absent_in_tx",
  "revalidate_prepared_tombstone_batch(batch)?",
  "batch.relations.writes.storage != storage",
  "taxonomy_port.as_ref()",
  "let txn = begin_storage_write(&self.db).await?;",
  "publish_forum_projection_scope_on_postgres_in_tx(",
  "txn.commit().await?;",
]) need(source.importWrite, marker, "FORUM-34O atomic import adapter");

const importCommands = source.importWrite
  .split(/pub async fn apply_prepared_(?:tombstone_)?batch\(/)
  .slice(1);
if (importCommands.length !== 1) {
  failures.push("expected exactly one admitted import command");
}
for (const command of importCommands) {
  let cursor = -1;
  for (const marker of [
    "batch.relations.writes.storage != storage",
    "revalidate_prepared_tombstone_batch(batch)?",
    "validate_batch_shape(security, relations)?",
    "taxonomy_port.as_ref()",
    "begin_storage_write(&self.db)",
    "lock_category_tree_in_tx(&txn, storage.for_adapter())",
    "ensure_target_ids_absent_in_tx(&txn, storage, relations)",
    "insert_import_category_with_port_in_tx",
    "insert_import_topic_in_tx",
    "insert_import_reply_with_tombstone_in_tx",
    "finalize_import_topic_in_tx",
    "publish_forum_projection_scope_on_postgres_in_tx",
    "verify_before_commit(&txn)",
    "txn.commit().await?",
  ]) {
    cursor = command.indexOf(marker, cursor + 1);
    if (cursor < 0) { failures.push(`bound import order: missing or out of order ${marker}`); break; }
  }
  const beginCount = command.split("begin_storage_write(&self.db).await?").length - 1;
  const commitCount = command.split("txn.commit().await?").length - 1;
  if (beginCount !== 1 || commitCount !== 1) {
    failures.push(`atomic adapter transaction count begin=${beginCount} commit=${commitCount}`);
  }
}

for (const marker of [
  "insert_import_category_with_port_in_tx(",
  "id: record.id",
  "port.lock_category_hierarchy_writer_in_tx(txn, storage.for_adapter())",
  "shift_category_siblings_for_insert_in_tx(",
  "sync_category_copy_in_tx(",
]) need(source.categoryImport, marker, "FORUM-34O category owner primitive");

for (const marker of [
  "prepare_import_topic(",
  "validate_topic_title(&record.title)?;",
  "normalize_discussion(record.body.clone())?",
  "prepare_topic_custom_fields_for_create",
  "validate_normalized_topic_tags",
  "insert_import_topic_in_tx(",
  "id: Set(prepared.record.id)",
  "status: Set(TopicStatus::Open)",
  "is_locked: Set(false)",
  "persist_import_admitted_in_tx(",
  "sync_channel_access_in_tx(",
  "sync_topic_tags_in_tx(",
  "delete_links_on::<forum_topic_tag::Entity>",
  "insert_on::<forum_topic_tag::Entity>",
  "adjust_topic_count_in_tx",
  "DomainEvent::ForumTopicCreated",
  "finalize_import_topic_in_tx(",
]) need(source.topicImport, marker, "FORUM-34O topic owner primitive");

for (const marker of [
  "prepare_import_reply(",
  "record.status == ReplyStatus::Deleted",
  "requires an admitted tombstone timestamp",
  "insert_import_reply_in_tx(",
  "allocate_reply_position_in_tx(",
  "id: Set(prepared.record.id)",
  "persist_import_admitted_in_tx(",
  "prepared.record.status == ReplyStatus::Approved",
  "adjust_reply_count_in_tx",
  "publish_topic_replied_in_tx(",
]) need(source.replyImport, marker, "FORUM-34O reply owner primitive");


for (const marker of [
  "checkpoint table",
  "receipt table",
  "replay journal table",
]) forbid(source.importWrite, marker, "Forum-local durable runner boundary");

// Imported entity UUIDs must come from admitted records. Internal owner rows
// intentionally retain their existing UUID allocation, so Uuid::new_v4 is not
// globally forbidden in the owner primitive files.
for (const [label, text] of [
  ["category", source.categoryImport],
  ["topic", source.topicImport],
  ["reply", source.replyImport],
]) {
  if (!text.includes("id: record.id") && !text.includes("id: Set(prepared.record.id)")) {
    failures.push(`${label} imported entity ID is not visibly caller-admitted`);
  }
}

if (failures.length > 0) {
  console.error("Forum FORUM-34O atomic prepared import content source failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Forum FORUM-34O atomic prepared import content source: ok");
