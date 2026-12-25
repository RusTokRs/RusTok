#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const scriptPath = path.resolve("scripts/verify/verify-forum-mention-persistence.mjs");

function writeFixture(root, relativePath, content) {
  const absolute = path.join(root, relativePath);
  mkdirSync(path.dirname(absolute), { recursive: true });
  writeFileSync(absolute, content);
}

function fixture(options = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-forum-mention-persistence-"));
  const migration = `
forum_relation_revisions
forum_user_mentions
forum_audience_mentions
forum_quotes
projection_fingerprint VARCHAR(64)
DatabaseBackend::Postgres
DatabaseBackend::Sqlite
forum_relation_revision_source_guard
forum_relation_revision_immutable_guard
forum_user_mentions_immutable_guard
forum_audience_mentions_immutable_guard
forum_quotes_immutable_guard
forum_quotes_target_guard
forum relation projections are immutable
'unmaterialized'
${options.missingImmutable ? "" : "append_only"}
`;
  writeFixture(
    root,
    "crates/modules/rustok-forum/src/migrations/m20260722_000004_add_forum_mention_quote_relations.rs",
    options.missingImmutable
      ? migration.replace("forum_user_mentions_immutable_guard", "")
      : migration,
  );
  writeFixture(
    root,
    "crates/modules/rustok-forum/src/migrations/m20260722_000005_seed_forum_relation_revisions.rs",
    options.missingSeed
      ? "DatabaseBackend::Postgres\nDatabaseBackend::Sqlite\n"
      : `
DatabaseBackend::Postgres
DatabaseBackend::Sqlite
forum_capture_topic_quote_content
forum_capture_reply_quote_content
AFTER INSERT ON forum_topic_translations
AFTER INSERT ON forum_reply_bodies
forum_relation_revisions
forum_relation_revision_quote_content_map
INSERT INTO forum_user_mentions
INSERT INTO forum_audience_mentions
INSERT INTO forum_quotes
'unmaterialized'
`,
  );
  const quoteValidation =
    "validate_quote_targets_in_tx(txn, prepared.tenant_id, &prepared.quotes).await?;";
  const firstWrite = "let revision = forum_relation_revision::ActiveModel";
  writeFixture(
    root,
    "crates/modules/rustok-forum/src/services/mention_relation.rs",
    `
SharedForumMentionReader
${options.missingReader ? "" : "rustok_profiles_ports::ProfileMentionReader"}
resolve_forum_mentions_with_reader
DatabaseTransaction
pub(crate) struct MentionRelationService;
pub(crate) async fn prepare() {}
pub(crate) async fn persist_in_tx() {}
lock_source_in_tx
ensure_prepared_matches_source_in_tx
latest_revision_in_tx
load_snapshot_in_tx
validate_quote_targets_in_tx
Sha256
projection_fingerprint
added_user_ids
replayed: true
ForumError::quote_target_unavailable()
ForumMentionEvent
TransactionalEventBus
publish_contract_in_tx_with_envelope_id
forum_domain_event::ActiveModel
let result = MentionRelationSyncResult
publish_added_target_events_in_tx
${options.lateQuoteValidation ? firstWrite : quoteValidation}
${options.lateQuoteValidation ? quoteValidation : firstWrite}
${options.notificationCall ? "rustok_notifications::deliver();" : ""}
${options.profileInternals ? "rustok_profiles::entities::profile::Entity;" : ""}
${options.publicService ? "pub struct MentionRelationService;" : ""}
`,
  );
  writeFixture(
    root,
    "crates/modules/rustok-forum/src/services/mention_relation_tests.rs",
    [
      "relation_revision_replay_diff_quotes_and_guards_are_atomic",
      "identical replay should persist idempotently",
      "cross-tenant quote revision must fail closed",
      "quote validation must run before the first relation write",
      "new_source_rows_receive_one_unmaterialized_relation_identity",
      "inherited_unmaterialized_baseline_does_not_reannounce_mentions",
      "persisted mention rows must be immutable",
    ].join("\n"),
  );
  writeFixture(
    root,
    "crates/modules/rustok-forum/src/migrations/mod.rs",
    [
      "mod m20260713_000011_add_forum_domain_events;",
      "mod m20260722_000004_add_forum_mention_quote_relations;",
      "mod m20260722_000005_seed_forum_relation_revisions;",
      "Box::new(m20260713_000011_add_forum_domain_events::Migration)",
      "Box::new(m20260722_000004_add_forum_mention_quote_relations::Migration)",
      "Box::new(m20260722_000005_seed_forum_relation_revisions::Migration)",
    ].join("\n"),
  );
  // The append-only event journal accepts both mention event types in place.
  writeFixture(
    root,
    "crates/modules/rustok-forum/src/migrations/m20260713_000011_add_forum_domain_events",
    "forum.mention.user_added\nforum.mention.audience_added\n",
  );
  writeFixture(
    root,
    "crates/modules/rustok-forum/src/services/mod.rs",
    options.missingRegistration ? "" : "mod mention_relation;",
  );
  writeFixture(
    root,
    "crates/modules/rustok-forum/src/entities/mod.rs",
    "forum_relation_revision\nforum_user_mention\nforum_audience_mention\nforum_quote\n",
  );
  writeFixture(
    root,
    "crates/modules/rustok-forum/src/error.rs",
    '"FORUM_QUOTE_TARGET_UNAVAILABLE"\n"FORUM_RELATION_REVISION_UNAVAILABLE"',
  );
  writeFixture(
    root,
    "crates/modules/rustok-forum/CRATE_API.md",
    [
      "forum_relation_revisions",
      "MentionRelationService",
      "persist_in_tx",
      "same transaction",
      options.missingSharedIdentity ? "" : "same event UUID",
      "globally unique immutable identity",
      "FORUM_QUOTE_TARGET_UNAVAILABLE",
      "source INSERT capture triggers",
      "forum.mention.user_added",
      "ForumRelationReadService",
    ].join("\n"),
  );
  return root;
}

function run(root) {
  return spawnSync("node", [scriptPath], {
    cwd: path.resolve("."),
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: "utf8",
  });
}

function withFixture(options, assertion) {
  const root = fixture(options);
  try {
    assertion(run(root));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("mention persistence verifier accepts owner-only contract", () => {
  withFixture({}, (result) => {
    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.match(result.stdout, /verification passed/);
  });
});

test("mention persistence verifier rejects notification delivery", () => {
  withFixture({ notificationCall: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /must publish owner events instead of calling Notifications/);
  });
});

test("mention persistence verifier rejects profile internals", () => {
  withFixture({ profileInternals: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /resolve identity through the Profiles mention reader port/);
  });
});

test("mention persistence verifier rejects public persistence service", () => {
  withFixture({ publicService: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /must remain crate-private/);
  });
});

test("mention persistence verifier requires immutable child guards", () => {
  withFixture({ missingImmutable: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /missing schema marker/);
  });
});

test("mention persistence verifier rejects quote validation after writes", () => {
  withFixture({ lateQuoteValidation: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /validated before the first relation write/);
  });
});

test("mention persistence verifier requires rollout seed triggers", () => {
  withFixture({ missingSeed: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /missing rollout seed marker/);
  });
});

test("mention persistence verifier requires the canonical module registration", () => {
  withFixture({ missingRegistration: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /owner persistence service is not registered/);
  });
});

test("mention persistence verifier requires shared event identity in the live contract", () => {
  withFixture({ missingSharedIdentity: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /same event UUID/);
  });
});


test("mention persistence verifier requires the explicit Profiles reader port", () => {
  withFixture({ missingReader: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /missing owner marker rustok_profiles_ports::ProfileMentionReader/);
  });
});
