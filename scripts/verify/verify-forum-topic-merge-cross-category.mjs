#!/usr/bin/env node

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { containsMarker, ledgerRowProblems } from "./lib/forum-source-verification.mjs";

const paths = {
  contract: "crates/modules/rustok-forum/contracts/forum-topic-merge-cross-category.json",
  cumulativeContract: "crates/modules/rustok-forum/contracts/forum-topic-merge-owner.json",
  docs: "crates/modules/rustok-forum/docs/forum-21m-topic-merge-cross-category.md",
  cumulativeDocs: "crates/modules/rustok-forum/docs/forum-21b-topic-merge-owner.md",
  owner: "crates/modules/rustok-forum/src/services/topic_merge.rs",
  migration:
    "crates/modules/rustok-forum/src/migrations/m20260803_000019_allow_cross_category_topic_merge_redirect_edges.rs",
  migrationsMod: "crates/modules/rustok-forum/src/migrations/mod.rs",
  test: "crates/modules/rustok-forum/tests/topic_merge_cross_category_sqlite.rs",
  subscriptionReconciliation:
    "crates/modules/rustok-forum/src/services/topic_merge_subscription_reconciliation.rs",
  readStateReconciliation:
    "crates/modules/rustok-forum/src/services/topic_merge_read_state_reconciliation.rs",
  tagReconciliation: "crates/modules/rustok-forum/src/services/topic_merge_tag_reconciliation.rs",
  voteReconciliation: "crates/modules/rustok-forum/src/services/topic_merge_vote_reconciliation.rs",
  audienceReconciliation:
    "crates/modules/rustok-forum/src/services/topic_merge_audience_reconciliation.rs",
  plan: "crates/modules/rustok-forum/docs/implementation-plan.md",
};

const read = (path) => readFileSync(path, "utf8");
// Layout-tolerant by policy: a marker describes an invariant, not where rustfmt or a prose editor put
// the newline. Tokens are unchanged, so an absent call or sentence is still absent.
const includesAll = (text, markers, label) => {
  for (const marker of markers) {
    assert.ok(containsMarker(text, marker), `${label} is missing marker: ${marker}`);
  }
};
const functionSource = (source, name, nextNames) => {
  const marker = `${name}(`;
  const start = source.indexOf(marker);
  assert.ok(start >= 0, `missing function ${name}`);
  const ends = nextNames
    .map((next) => source.indexOf(`\n${next}(`, start + marker.length))
    .filter((value) => value >= 0);
  const end = ends.length > 0 ? Math.min(...ends) : source.length;
  return source.slice(start, end);
};

const contract = JSON.parse(read(paths.contract));
const cumulativeContract = JSON.parse(read(paths.cumulativeContract));
const docs = read(paths.docs);
const cumulativeDocs = read(paths.cumulativeDocs);
const owner = read(paths.owner);
const migration = read(paths.migration);
const migrationsMod = read(paths.migrationsMod);
const test = read(paths.test);
const plan = read(paths.plan);
const reconciliations = [
  paths.subscriptionReconciliation,
  paths.readStateReconciliation,
  paths.tagReconciliation,
  paths.voteReconciliation,
  paths.audienceReconciliation,
].map((path) => [path, read(path)]);

assert.equal(contract.contract, "forum_topic_merge_cross_category_v1");
assert.equal(contract.task, "FORUM-21M");
assert.equal(contract.parent_task, "FORUM-21");
assert.equal(contract.extends, "FORUM-21B");
assert.equal(contract.status, "source_ready_maintainer_execution_pending");
assert.equal(contract.canonical_plan_status, "planned");
assert.equal(contract.owner_service, "ForumTopicMergeService");
assert.equal(contract.ordinary_method, "merge_topic");
assert.equal(contract.explicit_solution_method, "merge_topic_resolving_solution");
assert.equal(contract.shared_private_transaction_owner, "merge_topic_internal");
assert.equal(contract.authorization.required_permission, "forum_topics:manage");
assert.equal(contract.category_policy.source_and_target_may_differ, true);
assert.equal(contract.category_policy.source_and_target_categories_must_be_active, true);
assert.equal(
  contract.category_policy.source_topic_retains_source_category_id_as_archived_tombstone,
  true,
);
assert.equal(contract.category_policy.target_topic_retains_target_category_id, true);
assert.equal(contract.category_policy.category_topic_counts_change, true);
assert.equal(contract.category_policy.source_category_topic_count_delta, -1);
assert.equal(contract.category_policy.target_category_topic_count_delta, 0);
assert.equal(contract.category_policy.source_topic_and_reply_counters_written_together, true);
assert.equal(contract.category_policy.same_category_reply_count_change, 0);
assert.equal(
  contract.category_policy.cross_category_source_reply_count_delta,
  "-moved_published_reply_count",
);
assert.equal(
  contract.category_policy.cross_category_target_reply_count_delta,
  "+moved_published_reply_count",
);
assert.equal(contract.category_policy.counter_arithmetic_is_checked_and_fail_closed, true);
assert.equal(contract.serialization.category_counter_scopes_are_sorted_and_deduplicated, true);
assert.equal(contract.semantic_event_compatibility.event_type, "forum.topic.merged");
assert.equal(contract.semantic_event_compatibility.schema_version, 1);
assert.equal(contract.semantic_event_compatibility.payload_changed, false);
assert.equal(contract.semantic_event_compatibility.category_id_is_retained_target_category, true);
assert.equal(contract.semantic_event_compatibility.source_category_id_added_to_payload, false);
assert.equal(contract.semantic_event_compatibility.receipt_schema_changed, false);
assert.equal(contract.semantic_event_compatibility.post_merge_reconciliation_owners_changed, true);
assert.equal(
  contract.redirect_edge_migration.migration,
  "m20260803_000019_allow_cross_category_topic_merge_redirect_edges",
);
assert.equal(contract.redirect_edge_migration.source_category_may_differ_from_receipt_category, true);
assert.equal(contract.redirect_edge_migration.target_category_must_equal_receipt_category, true);
assert.equal(contract.redirect_edge_migration.unique_source_edge_is_unchanged, true);
assert.equal(contract.redirect_edge_migration.down_restores_same_category_guard, true);
assert.deepEqual(contract.projection_invalidation.cross_category_targets, [
  "source_topic",
  "target_topic",
  "source_category",
  "target_category",
]);
assert.equal(contract.projection_invalidation.category_targets_are_deduplicated, true);
assert.equal(contract.idempotency.cross_category_counters_are_not_reapplied, true);
assert.equal(contract.atomicity.partial_cross_category_merge_is_possible, false);
assert.equal(contract.migration_added, true);

assert.equal(cumulativeContract.latest_policy_slice, "FORUM-21L");
assert.equal(cumulativeContract.latest_category_slice, "FORUM-21M");
assert.equal(cumulativeContract.bounds.same_category_only, false);
assert.equal(cumulativeContract.cross_category_merge.task, "FORUM-21M");
assert.equal(
  cumulativeContract.cross_category_merge.redirect_edge_migration,
  "m20260803_000019_allow_cross_category_topic_merge_redirect_edges",
);
assert.equal(cumulativeContract.cross_category_merge.receipt_schema_changed, false);
assert.equal(cumulativeContract.cross_category_merge.event_contract_changed, false);
assert.equal(cumulativeContract.cross_category_merge.migration_added, true);

includesAll(
  migration,
  [
    // The file *is* that migration, so its own name is no longer repeated inside it.
    "CREATE OR REPLACE FUNCTION forum_validate_topic_merge_redirect_edge()",
    "source.id = NEW.source_topic_id",
    "source.status::text = 'archived'",
    "source.is_locked = TRUE",
    "source.reply_count = 0",
    "target.id = NEW.target_topic_id",
    "target.category_id = NEW.category_id",
    "DROP TRIGGER IF EXISTS forum_05_topic_merge_redirect_edge",
    "CREATE TRIGGER forum_05_topic_merge_redirect_edge",
    "const POSTGRES_DOWN",
    "source.category_id = NEW.category_id",
    "const SQLITE_DOWN",
  ],
  "cross-category redirect migration",
);
const postgresUp = migration.slice(
  migration.indexOf('const POSTGRES_UP: &str = r#"'),
  migration.indexOf('const POSTGRES_DOWN: &str = r#"'),
);
const sqliteUp = migration.slice(
  migration.indexOf('const SQLITE_UP: &str = r#"'),
  migration.indexOf('const SQLITE_DOWN: &str = r#"'),
);
assert.ok(!postgresUp.includes("source.category_id = NEW.category_id"));
assert.ok(!sqliteUp.includes("source.category_id = NEW.category_id"));
assert.ok(postgresUp.includes("target.category_id = NEW.category_id"));
assert.ok(sqliteUp.includes("target.category_id = NEW.category_id"));
includesAll(
  migrationsMod,
  [
    "mod m20260803_000019_allow_cross_category_topic_merge_redirect_edges;",
    "m20260803_000019_allow_cross_category_topic_merge_redirect_edges::Migration",
  ],
  "migration registration",
);

includesAll(
  owner,
  [
    // The owner imports only the entity modules it uses; lifecycle validation lives in the shared
    // category service, which the next markers pin by call.
    "forum_category, forum_domain_event, forum_reply, forum_solution, forum_topic,",
    // rustfmt splits the two-element slice literal across lines.
    "preliminary_source.category_id,\n                preliminary_target.category_id,",
    "let source_category_id = source.category_id;",
    "let target_category_id = target.category_id;",
    "ensure_categories_active_in_tx(",
    "transfer_cross_category_reply_counters_in_tx(",
    "categories.sort();",
    "categories.dedup();",
    "source.topic_count <= 0 || target.topic_count <= 0",
    "source_active.topic_count = Set(source_topic_count)",
    "source.reply_count < moved_published_reply_count",
    ".checked_sub(moved_published_reply_count)",
    ".checked_add(moved_published_reply_count)",
    "source_active.reply_count = Set(source_reply_count);",
    "target_active.reply_count = Set(target_reply_count);",
    "if target_category_id != source_category_id",
    "source_active.status = Set(TopicStatus::Archived);",
    "source_active.is_locked = Set(true);",
    "schema_version: Set(FORUM_TOPIC_MERGED_SCHEMA_VERSION)",
  ],
  "cross-category merge owner",
);
assert.ok(
  !owner.includes("Forum topic merge requires source and target topics in the same category"),
  "same-category rejection must be removed",
);
assert.equal((owner.match(/self\.db\.begin\(\)\.await\?/g) ?? []).length, 1);
assert.equal((owner.match(/publish_forum_topic_projection_in_tx\(/g) ?? []).length, 2);
assert.equal((owner.match(/publish_forum_category_projection_in_tx\(/g) ?? []).length, 2);

const receiptLookup = owner.indexOf("forum_topic_merge_operation::Entity::find_by_id");
const preliminaryRead = owner.indexOf("let preliminary_source =");
const categoryLocks = owner.indexOf("lock_merge_counter_scopes_in_tx(", preliminaryRead);
const topicLocks = owner.indexOf("lock_topics_in_tx(&txn", categoryLocks);
const categoryValidation = owner.indexOf("ensure_categories_active_in_tx(", topicLocks);
const solutionPlan = owner.indexOf("let solution_plan = plan_solution_merge", categoryValidation);
const replyMove = owner.indexOf("move_replies_in_tx(", solutionPlan);
// The category counter transfer runs after the reply rows move; both are transactional writes over
// disjoint tables, so only "before the event" is an invariant.
const counterTransfer = owner.indexOf(
  "transfer_cross_category_reply_counters_in_tx(",
  replyMove,
);
const eventInsert = owner.indexOf("forum_domain_event::ActiveModel", replyMove);
const receiptInsert = owner.indexOf("forum_topic_merge_operation::ActiveModel", eventInsert);
const invalidation = owner.indexOf("publish_forum_topic_projection_in_tx(", receiptInsert);
const followUp = owner.indexOf("reconcile_topic_merge_follow_up_relations_in_tx(", receiptInsert);
assert.ok(receiptInsert < followUp && followUp < invalidation);
assert.ok(receiptLookup < preliminaryRead);
assert.ok(preliminaryRead < categoryLocks && categoryLocks < topicLocks);
assert.ok(topicLocks < categoryValidation && categoryValidation < solutionPlan);
assert.ok(solutionPlan < replyMove && counterTransfer < eventInsert);
assert.ok(replyMove < eventInsert && eventInsert < receiptInsert && receiptInsert < invalidation);

const payload = functionSource(owner, "fn topic_merged_payload", [
  "async fn validate_existing_semantic_event_in_tx",
]);
includesAll(
  payload,
  [
    '"operation_id": operation_id',
    '"source_topic_id": source_topic_id',
    '"target_topic_id": target_topic_id',
    '"category_id": category_id',
    '"moved_reply_count": moved_reply_count',
    '"moved_published_reply_count": moved_published_reply_count',
    '"resulting_published_reply_count": resulting_published_reply_count',
    '"position_offset": position_offset',
    '"reason": reason',
  ],
  "schema-one merge payload",
);
assert.ok(!payload.includes("source_category_id"));
assert.ok(!owner.includes("FORUM_TOPIC_MERGED_CROSS_CATEGORY_SCHEMA_VERSION"));
assert.ok(!owner.includes('"cross_category"'));

includesAll(
  test,
  [
    "cross_category_topic_merge_transfers_published_reply_counters_once",
    "cross_category_topic_merge_rolls_back_on_source_counter_drift",
    "assert_category_counters(&db, tenant_id, source_category_id, 0, 0)",
    "assert_category_counters(&db, tenant_id, target_category_id, 1, 3)",
    "assert_eq!(payload_object.len(), 9);",
    '!payload_object.contains_key("source_category_id")',
    "assert_eq!(new_projection_ids.len(), 4);",
    'error.stable_code(), "FORUM_VALIDATION_FAILED"',
    "assert_eq!(merge_operation_count(&db, tenant_id).await?, 0);",
  ],
  "cross-category SQLite regression",
);

for (const [path, reconciliation] of reconciliations) {
  includesAll(
    reconciliation,
    [
      'const FORUM_TOPIC_MERGED_EVENT_TYPE: &str = "forum.topic.merged";',
      "event.schema_version != 1",
      "event.payload != expected_payload",
    ],
    `unchanged reconciliation ${path}`,
  );
}

includesAll(
  docs,
  [
    "# FORUM-21M checked cross-category topic merge",
    "`source_ready_maintainer_execution_pending`",
    paths.contract,
    "source category `topic_count` decreases once; target count is unchanged",
    "m20260803_000019_allow_cross_category_topic_merge_redirect_edges",
    "forum.topic.merged / schema version 1",
    "No command above was run by the implementation agent",
  ],
  "FORUM-21M handoff",
);
includesAll(
  cumulativeDocs,
  [
    "FORUM-21M",
    "Cross-category category counters",
    paths.contract,
  ],
  "cumulative merge handoff",
);
// The plan holds one ledger row per task; the slice statements live in the handoff documents pinned
// above, so only the ledger row is checked here.

assert.deepEqual(
  ledgerRowProblems(plan, "FORUM-21", {
    mentions: ["move/merge/split/fork/range owners"],
  }),
  [],
);

console.log(
  "FORUM-21M checked cross-category topic merge source is ready; FORUM-21 is in progress.",
);
