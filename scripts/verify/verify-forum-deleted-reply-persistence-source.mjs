#!/usr/bin/env node

import fs from "node:fs";

function read(path) {
  return fs.readFileSync(path, "utf8");
}

function need(text, marker, label) {
  if (!text.includes(marker)) throw new Error(`${label}: missing ${marker}`);
}

function forbid(text, marker, label) {
  if (text.includes(marker)) throw new Error(`${label}: forbidden ${marker}`);
}

const files = {
  services: "crates/modules/rustok-forum/src/services/mod.rs",
  tombstoneAdmission: "crates/modules/rustok-forum/src/import_tombstone_preparation.rs",
  writer: "crates/modules/rustok-forum/src/services/import_write.rs",
  legacyWriter: "crates/modules/rustok-forum/src/services/import_write.rs",
  replyImport: "crates/modules/rustok-forum/src/services/reply_owner.rs",
  legacyReplyImport: "crates/modules/rustok-forum/src/services/reply_owner.rs",
  replyOwner: "crates/modules/rustok-forum/src/services/reply_owner.rs",
  relationImport: "crates/modules/rustok-forum/src/services/mention_relation.rs",
  relationOwner: "crates/modules/rustok-forum/src/services/mention_relation.rs",
  postgres: "crates/modules/rustok-forum/src/migrations/m20260713_000009_add_forum_soft_delete_revisions/postgres_up.rs",
  sqlite: "crates/modules/rustok-forum/src/migrations/m20260713_000009_add_forum_soft_delete_revisions/sqlite_revisions.rs",
};

const source = Object.fromEntries(
  Object.entries(files).map(([key, path]) => [key, read(path)]),
);

for (const marker of ["mod import_write;", "mod reply_owner;"]) need(source.services, marker, "Forum canonical owner wiring");
for (const marker of [
  "pub async fn apply_prepared_batch",
  "ForumPreparedImportTombstoneBatch",
  "revalidate_prepared_tombstone_batch",
  "ForumImportTombstonePreparer",
  "validate_batch_shape",
  "prepare_import_reply_with_tombstone",
  "insert_import_reply_with_tombstone_in_tx",
  "approved_reply_aggregates",
  "publish_forum_projection_scope_on_postgres_in_tx",
  "begin_storage_write(&self.db)",
  "txn.commit().await?",
]) need(source.writer, marker, "atomic admitted import writer");
forbid(source.writer, "pub async fn apply_prepared_tombstone_batch", "single import writer");
if ((source.writer.match(/pub async fn apply_prepared_batch/g) || []).length !== 1) throw new Error("expected exactly one import command");
const tombstoneOwner = source.replyImport.slice(0, source.replyImport.indexOf("pub(crate) struct PreparedImportReplyInsert"));
for (const marker of [
  "pub struct ForumPreparedImportTombstoneBatch",
  "pub struct ForumPreparedDeletedReplyTombstone",
  "MissingDeletedReplyTombstone",
  "LiveReplyHasTombstone",
  "TombstonePredatesCreation",
]) need(source.tombstoneAdmission, marker, "FORUM-34P tombstone admission baseline");

for (const marker of [
  "prepare_import_reply_with_tombstone",
  "insert_import_reply_with_tombstone_in_tx",
  "ReplyStatus::Deleted",
  "SuppressAddedTargetEvents",
  "persist_import_reply_tombstone_in_tx",
  "count_import_delete_revisions_in_tx",
  "status: Set(ReplyStatus::Pending)",
  "SET status = 'deleted', deleted_at = $1, updated_at = $1",
  "SET status = 'deleted', deleted_at = ?, updated_at = ?",
  "status = 'pending' AND deleted_at IS NULL",
  "revision_reason = 'delete'",
  "SET created_at = $1",
  "SET created_at = ?",
  "Forum import reply tombstone must create exactly one delete revision",
  "Historical reconstruction differs from interactive create",
]) need(tombstoneOwner, marker, "FORUM-34Q deleted reply owner primitive");

for (const marker of [
  "pub(crate) fn prepare_import_reply",
  "pub(crate) async fn insert_import_reply_in_tx",
  "record.status == ReplyStatus::Deleted",
  "requires an admitted tombstone timestamp",
]) need(source.legacyReplyImport, marker, "FORUM-34O live reply primitive baseline");


for (const marker of [
  "CURRENT_TIMESTAMP",
  "Utc::now()",
  "ForumTopicReplied",
  "ForumReplyStatusChanged",
  "adjust_reply_count_in_tx",
  "adjust_counters_in_tx",
  "UserStatsService::adjust_reply_count_in_tx",
  ".begin(",
  ".commit(",
]) forbid(tombstoneOwner, marker, "deleted reply historical owner primitive");

forbid(
  tombstoneOwner,
  "parent.status == ReplyStatus::Deleted",
  "historical deleted-parent reconstruction",
);

for (const marker of [
  "deletedTimestamp",
  "deleted_at_ms",
]) forbid(
  read("crates/modules/rustok-forum/src/import_mapping.rs"),
  marker,
  "canonical NodeBB mapping must remain tombstone-sidecar free",
);

console.log("Forum FORUM-34Q deleted reply persistence source: ok");
