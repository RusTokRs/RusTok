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
  lib: "crates/modules/rustok-forum/src/lib.rs",
  mentions: "crates/modules/rustok-forum/src/mentions.rs",
  relationPreparation: "crates/modules/rustok-forum/src/import_relation_preparation.rs",
  relationOwner: "crates/modules/rustok-forum/src/services/mention_relation.rs",
  services: "crates/modules/rustok-forum/src/services/mod.rs",
};

const source = Object.fromEntries(
  Object.entries(files).map(([key, path]) => [key, read(path)]),
);

function region(source, start, end, label) {
  const first = source.indexOf(start);
  const last = source.indexOf(end, first);
  if (first < 0 || last <= first) {
    failures.push(`${label}: missing owner boundary`);
    return "";
  }
  return source.slice(first, last);
}

need(source.lib, "pub mod mentions;", "Forum mention owner wiring");
need(source.services, "mod mention_relation;", "Forum relation owner wiring");
const mentionsImport = region(
  source.mentions,
  "pub(crate) fn from_import_admission(",
  "pub fn users(",
  "admitted mention constructor",
);
const relationImport = region(
  source.relationOwner,
  "pub(crate) async fn persist_import_admitted_in_tx(",
  "fn validate_import_relation_source(",
  "import relation persistence",
);

for (const marker of [
  'pub(crate) fn from_import_admission(',
  'normalize_profile_handle(&handle)',
  'handle must already be normalized',
  'maps multiple handles onto one user',
  'FORUM_MAX_MENTION_TARGETS_PER_REVISION',
  'ResolvedForumMention { user_id, handle }',
]) need(mentionsImport, marker, "FORUM-34N admitted mention constructor");
for (const marker of [
  'ProfilesReader',
  'resolve_forum_mentions(',
  '.await',
  'Uuid::new_v4',
]) forbid(mentionsImport, marker, "admitted mention constructor boundary");

for (const marker of [
  'pub(crate) async fn persist_import_admitted_in_tx(',
  'txn: &DatabaseTransaction',
  'ForumPreparedImportContentRelations',
  'ForumImportRelationEventMode',
  'validate_import_relation_source(relation)?;',
  'normalize_locale_tag(&relation.locale)',
  'extract_forum_mention_candidates(document, policy)',
  'ForumResolvedMentions::from_import_admission(',
  'projection_fingerprint(',
  'PreparedMentionRelations {',
  'persistence.persist_in_tx(txn, prepared).await?',
  'self.persist_in_tx(txn, prepared).await?',
  'event_bus: None',
  'EmitAddedTargetEvents',
  'SuppressAddedTargetEvents',
  'does not support admitted quote revisions yet',
]) need(relationImport, marker, "FORUM-34N relation persistence bridge");

for (const marker of [
  'SecurityContext',
  'resolve_forum_mentions(',
  'ProfileService::',
  'DatabaseConnection',
  'TransactionTrait',
  '.begin(',
  '.commit(',
  '.insert(',
  'ActiveModel',
  'Uuid::new_v4',
]) forbid(relationImport, marker, "relation bridge single-owner boundary");

for (const marker of [
  'pub(crate) async fn persist_in_tx(',
  'lock_source_in_tx(txn, prepared.tenant_id, prepared.target).await?;',
  'ensure_prepared_matches_source_in_tx(txn, &prepared).await?;',
  'latest_revision_in_tx',
  'projection_fingerprint',
  'publish_added_target_events_in_tx',
]) need(source.relationOwner, marker, "existing relation owner persistence baseline");


if (failures.length > 0) {
  console.error("Forum source guard failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Forum FORUM-34N owner import relation persistence source: ok");
