#!/usr/bin/env node

import { containsMarker } from "./lib/forum-source-verification.mjs";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

const paths = {
  migration:
    "crates/modules/rustok-forum/src/migrations/m20260806_000025_add_forum_topic_route_tombstone_visibility.rs",
  generationMigration:
    "crates/modules/rustok-forum/src/migrations/m20261209_000049_version_forum_route_delete_visibility.rs",
  migrationsMod: "crates/modules/rustok-forum/src/migrations/mod.rs",
  topicOwner: "crates/modules/rustok-forum/src/services/topic_owner.rs",
  servicesMod: "crates/modules/rustok-forum/src/services/mod.rs",
  snapshotOwner:
    "crates/modules/rustok-forum/src/services/topic_route_tombstone_visibility.rs",
  categoryVisibility: "crates/modules/rustok-forum/src/services/category_visibility.rs",
  topicAudienceLock: "crates/modules/rustok-forum/src/services/topic_audience_lock.rs",
  graphql: "crates/modules/rustok-forum/src/graphql/topic_route_query.rs",
  native:
    "crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs",
  host: "apps/storefront/src/forum_topic_route.rs",
  contract:
    "crates/modules/rustok-forum/contracts/forum-topic-route-tombstone-visibility-owner.json",
  test: "crates/modules/rustok-forum/tests/topic_route_tombstone_visibility_contract.rs",
  docs: "crates/modules/rustok-forum/docs/README.md",
};

function read(relativePath) {
  const absolutePath = path.join(repoRoot, relativePath);
  if (!existsSync(absolutePath)) {
    failures.push(`${relativePath}: expected file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireText(content, marker, label) {
  if (!containsMarker(content, marker)) failures.push(`${label}: missing ${marker}`);
}

function forbidText(content, marker, label) {
  if (content.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
}

function requireOrder(content, markers, label) {
  let previous = -1;
  for (const marker of markers) {
    const position = content.indexOf(marker);
    if (position < 0) {
      failures.push(`${label}: missing ordered marker ${marker}`);
      continue;
    }
    if (position < previous) failures.push(`${label}: marker appears out of order ${marker}`);
    previous = position;
  }
}

const source = Object.fromEntries(
  Object.entries(paths).map(([key, value]) => [key, read(value)]),
);

let contract = null;
try {
  contract = JSON.parse(source.contract);
} catch (error) {
  failures.push(`${paths.contract}: invalid JSON (${error.message})`);
}

for (const marker of [
  "forum_topic_route_tombstone_visibility",
  "forum_topic_route_tombstone_channels",
  "route_channel_count BIGINT NOT NULL",
  "route_channel_digest VARCHAR(64) NOT NULL",
  "route_channel_digest ~ '^[0-9a-f]{64}$'",
  "route_channel_digest NOT GLOB '*[^0-9a-f]*'",
  "forum topic route tombstone visibility is append-only",
  "DatabaseBackend::Postgres",
  "DatabaseBackend::Sqlite",
]) {
  requireText(source.migration, marker, paths.migration);
}
requireText(
  source.migrationsMod,
  "m20260806_000025_add_forum_topic_route_tombstone_visibility",
  paths.migrationsMod,
);

for (const marker of [
  "PRIMARY KEY (tenant_id, topic_id, deletion_generation)",
  "FOREIGN KEY (tenant_id, topic_id, deletion_generation)",
  "WHERE deletion_generation > 1",
  "forum topic route tombstone visibility is append-only",
]) {
  requireText(source.generationMigration, marker, paths.generationMigration);
}
requireText(source.migrationsMod, "m20261209_000049_version_forum_route_delete_visibility", paths.migrationsMod);

requireOrder(
  source.topicOwner,
  [
    "ForumTopicRouteTombstoneVisibilityService::lock_category_scope_in_tx(",
    "claim_topic_delete_in_tx(&txn, tenant_id, topic_id).await?",
    "ForumTopicRouteTombstoneVisibilityService::lock_topic_audience_scope_in_tx(",
    "ForumTopicRouteTombstoneVisibilityService::record_locked_delete_snapshot_in_tx(",
    "ForumTopicRouteService::record_delete_tombstones_in_tx(",
    "mark_topic_thread_deleted_in_tx(&txn, tenant_id, topic_id).await?",
  ],
  paths.topicOwner,
);
// How the owner module pulls the implementation in is a layout detail: `include!` inside
// `mod topic_owner { .. }` and a `#[path = ..] pub mod` declaration both keep
// `route_tombstone_visibility` inside the internal owner module, which is what this boundary
// actually asserts. Pinning one spelling made the guard red on a tree that satisfies it.
if (
  !/include!\(\s*"topic_route_tombstone_visibility\.rs"\s*\)/.test(source.topicOwner) &&
  !/#\[path\s*=\s*"topic_route_tombstone_visibility\.rs"\s*\]\s*\npub\s+mod\s+route_tombstone_visibility;/.test(
    source.topicOwner,
  )
) {
  failures.push(
    `${paths.topicOwner}: topic route tombstone visibility must be composed into the owner module with include! or a #[path] module declaration`,
  );
}
requireText(
  source.servicesMod,
  "ForumTopicRouteTombstoneVisibilityService",
  paths.servicesMod,
);

for (const marker of [
  "lock_category_tree_in_tx(txn, tenant_id).await",
  "lock_topic_audience_scopes_in_tx(txn, tenant_id, &[topic_id]).await",
  "is_category_public_to_anonymous_with_port( port, txn, txn.into(), tenant_id, topic.category_id, )",
  "load_policy_for_topic_with_port(port, txn, txn.into(), tenant_id, topic)",
  "ForumAudienceEvaluator::decide(",
  "SecurityContext::public_read()",
  "topic.status == TopicStatus::Open",
  "route_channel_count",
  "route_channel_digest",
  "stored_channels != channel_slugs",
  "previous.deletion_generation.checked_add(1)",
  "topic.deleted_at IS NOT NULL",
  "snapshot.deletion_generation",
  "load_snapshot(&self.db, storage, topic_id, true).await? == Some(snapshot)",
  "validate_sealed_channel_scope",
  "pub async fn can_disclose_public_gone(",
]) {
  requireText(source.snapshotOwner, marker, paths.snapshotOwner);
}
for (const marker of [
  "async_graphql",
  "axum::",
  "forum_category_policy::",
  "GqlForumStorefrontTopicRouteDecisionDisposition",
  "StorefrontForumTopicRouteDisposition",
  "StatusCode::GONE",
]) {
  forbidText(source.snapshotOwner, marker, paths.snapshotOwner);
}
for (const marker of [
  "StoredForumTopicRouteTombstoneVisibility",
  "route_channel_digest",
  "load_snapshot_channel_slugs",
]) {
  forbidText(source.servicesMod, marker, paths.servicesMod);
}

requireText(
  source.topicAudienceLock,
  "pub(crate) async fn lock_topic_audience_scopes_in_tx(",
  paths.topicAudienceLock,
);
requireText(
  source.categoryVisibility,
  "pub(crate) async fn is_category_public_to_anonymous",
  paths.categoryVisibility,
);

const nativeRouteStart = source.native.indexOf("async fn storefront_topic_route_native(");
const nativeRouteEnd = source.native.indexOf("fn map_native_topic_route_resolution(", nativeRouteStart);
if (nativeRouteStart < 0 || nativeRouteEnd < nativeRouteStart) failures.push("native route owner region missing");
for (const content of [source.graphql, source.native.slice(nativeRouteStart, nativeRouteEnd)]) {
  requireText(
    content,
    "ForumTopicRouteTombstoneVisibilityService",
    "FORUM-24K transport consumer",
  );
  requireText(content, ".can_disclose_public_gone(", "FORUM-24K transport consumer");
  for (const forbidden of [
    "forum_topic_route_tombstone_visibility",
    "forum_topic_route_tombstone_channels",
    "SELECT ",
  ]) {
    forbidText(content, forbidden, "FORUM-24K transport consumer");
  }
}
requireText(source.host, "StatusCode::GONE", paths.host);
forbidText(
  source.host,
  "ForumTopicRouteTombstoneVisibilityService",
  paths.host,
);
forbidText(source.host, "can_disclose_public_gone", paths.host);

for (const marker of [
  "migration_adds_sealed_append_only_snapshot_storage",
  "delete_matches_canonical_policy_lock_order_before_snapshot",
  "snapshot_reuses_visibility_and_lock_owners_and_seals_exact_channel_scope",
  "this_slice_does_not_publish_gone_transport_or_http_policy",
  "deletion_generation_migration_retains_history_and_refuses_lossy_downgrade",
]) {
  requireText(source.test, marker, paths.test);
}

// Canonical living documentation, not a removed historical status report.
for (const marker of ["FORUM-24J", "FORUM-24K", "SHA-256", "route-channel snapshot", "selected provider", "writer transaction"]) {
  requireText(source.docs, marker, paths.docs);
}

if (contract) {
  if (contract.task !== "FORUM-24J") failures.push(`${paths.contract}: task must be FORUM-24J`);
  if (contract.owner !== "ForumTopicRouteTombstoneVisibilityService") {
    failures.push(`${paths.contract}: unexpected owner`);
  }
  if (contract.storage?.route_channel_count_sealed !== true) {
    failures.push(`${paths.contract}: channel count must be sealed`);
  }
  if (contract.storage?.route_channel_sha256_digest_sealed !== true) {
    failures.push(`${paths.contract}: channel digest must be sealed`);
  }
  if (contract.storage?.parent_primary_key?.join(",") !== "tenant_id,topic_id,deletion_generation" ||
      contract.storage?.channel_primary_key?.join(",") !== "tenant_id,topic_id,deletion_generation,channel_slug") {
    failures.push(`${paths.contract}: snapshot and channel identities must include deletion generation`);
  }
  if (contract.disclosure_reader?.currently_deleted_topic_required !== true ||
      contract.disclosure_reader?.latest_generation_only !== true ||
      contract.disclosure_reader?.storage_binding !== "StorageScope" ||
      contract.replay?.each_successful_delete_appends_generation !== true) {
    failures.push(`${paths.contract}: disclosure must follow the current deletion generation`);
  }
  if (contract.replay?.existing_channels_appended !== false) {
    failures.push(`${paths.contract}: replay must never append channels`);
  }
}

if (failures.length > 0) {
  console.error("forum topic route tombstone visibility verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("forum topic route tombstone visibility verification passed");
