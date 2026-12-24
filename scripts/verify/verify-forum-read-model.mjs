#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";

const args = new Set(process.argv.slice(2));
const staticOnly = args.has("--static-only");

if (args.has("--help")) {
  console.log(`Usage:
  node scripts/verify/verify-forum-read-model.mjs [--static-only]

Checks the bounded keyset-cursor contract for forum categories, topics, and replies.`);
  process.exit(0);
}

for (const arg of args) {
  if (!["--static-only", "--help"].includes(arg)) {
    fail(`unknown argument: ${arg}`);
  }
}

const paths = {
  dto: "crates/modules/rustok-forum/src/dto/read_model.rs",
  flexAttached: "crates/modules/flex/src/attached.rs",
  flexLib: "crates/modules/flex/src/lib.rs",
  topicService: "crates/modules/rustok-forum/src/services/topic.rs",
  serviceOwner: "crates/modules/rustok-forum/src/services/read_model_owner.rs",
  // The canonical owner applies the read caps; no separate compat module exists.
  compatibility: "crates/modules/rustok-forum/src/services/read_model_owner.rs",
  categoryOwner: "crates/modules/rustok-forum/src/services/category_owner.rs",
  servicesRegistry: "crates/modules/rustok-forum/src/services/mod.rs",
  topicDto: "crates/modules/rustok-forum/src/dto/topic.rs",
  replyDto: "crates/modules/rustok-forum/src/dto/reply.rs",
  sqliteTest: "crates/modules/rustok-forum/tests/read_model_cursor_sqlite.rs",
  postgresTest: "crates/modules/rustok-forum/tests/read_model_cursor_postgres.rs",
  migration:
    "crates/modules/rustok-forum/src/migrations/m20260713_000012_add_forum_read_model_indexes.rs",
};

function fail(message) {
  console.error("forum read-model verification failed:");
  console.error(`- ${message}`);
  process.exit(1);
}

function text(path) {
  if (!existsSync(path)) fail(`${path}: required file is missing`);
  return readFileSync(path, "utf8");
}

function verifyStatic() {
  const dto = text(paths.dto);
  const flexAttached = text(paths.flexAttached);
  const flexLib = text(paths.flexLib);
  const topicService = text(paths.topicService);
  const sharedOrder = paths.topicService;
  const service = text(paths.serviceOwner);
  const compatibility = text(paths.compatibility);
  const categoryOwner = text(paths.categoryOwner);
  const servicesRegistry = text(paths.servicesRegistry);
  const topicDto = text(paths.topicDto);
  const replyDto = text(paths.replyDto);
  const migration = text(paths.migration);
  text(paths.sqliteTest);
  text(paths.postgresTest);

  for (const token of [
    "DEFAULT_FORUM_READ_LIMIT: u64 = 20",
    "MAX_FORUM_READ_LIMIT: u64 = 100",
    "CategoryCursorQuery",
    "TopicCursorQuery",
    "ReplyCursorQuery",
    "CategoryCursorPage",
    "TopicCursorPage",
    "ReplyCursorPage",
  ]) {
    if (!dto.includes(token)) fail(`${paths.dto}: missing token ${token}`);
  }

  for (const token of [
    "list_categories",
    "list_topics",
    "list_replies",
    "CATEGORY_CURSOR_VERSION",
    "REPLY_CURSOR_VERSION",
    "row.canonical.position",
    "order_by_asc(forum_reply::Column::Position)",
    "TopicListCursor::decode",
    "order_topic_list(select)",
    "topic_list_after_condition(&after)",
    "topic_list_cursor(topic).encode()",
  ]) {
    if (!service.includes(token)) fail(`${paths.serviceOwner}: missing token ${token}`);
  }
  // The single topic order lives in the shared helper, not in each reader.
  for (const token of [
    "order_by_desc(forum_topic::Column::IsPinned)",
    "order_by_with_nulls(",
    "NullOrdering::Last",
    "order_by_desc(forum_topic::Column::UpdatedAt)",
    "order_by_desc(forum_topic::Column::Id)",
  ]) {
    if (!text(sharedOrder).includes(token)) fail(`${sharedOrder}: missing order key ${token}`);
  }
  for (const legacy of ["TOPIC_CURSOR_VERSION", "decode_topic_cursor", "encode_topic_cursor"]) {
    if (service.includes(legacy)) fail(`${paths.serviceOwner}: legacy topic cursor token ${legacy}`);
  }

  const overfetches = service.match(/\.limit\((?:limit|MAX_FORUM_CATEGORY_TREE_NODES) \+ 1\)/g) ?? [];
  if (overfetches.length !== 3) {
    fail(`${paths.serviceOwner}: expected 3 limit+1 keyset overfetches, found ${overfetches.length}`);
  }
  if (service.includes(".paginate(")) {
    fail(`${paths.serviceOwner}: canonical cursor service must not use offset pagination`);
  }
  for (const token of [
    "idx_forum_categories_cursor",
    "idx_forum_topics_cursor",
    "idx_forum_replies_keyset",
  ]) {
    if (!migration.includes(token)) fail(`${paths.migration}: missing index ${token}`);
  }

  for (const token of [
    "AttachedPayloadResolutionInput",
    "resolve_attached_payloads",
    "MAX_ATTACHED_TRANSLATION_STORAGE_BATCH",
    "load_attached_translation_localized_values",
  ]) {
    if (!flexAttached.includes(token)) fail(`${paths.flexAttached}: missing token ${token}`);
  }

  for (const token of [
    "AttachedPayloadResolutionInput",
    "resolve_attached_payloads",
  ]) {
    if (!flexLib.includes(token)) fail(`${paths.flexLib}: missing public batch export ${token}`);
  }

  const hydrateStart = topicService.indexOf("async fn hydrate_topic_list_items");
  const hydrateEnd = topicService.indexOf("async fn upsert_translation_in_tx", hydrateStart);
  if (hydrateStart < 0 || hydrateEnd < 0 || hydrateEnd <= hydrateStart) {
    fail(`${paths.topicService}: hydrate_topic_list_items boundaries are not stable`);
  }
  const hydrate = topicService.slice(hydrateStart, hydrateEnd);
  for (const marker of ["begin_localized_quote_read(&self.db)", "topic_ids.chunks(MAX_ATTACHED_VALUES_BATCH)", "read_verified_localized_batch(", "self.flex_participant()?", "resolver.resolve("]) {
    if (!hydrate.includes(marker)) fail(`${paths.topicService}: topic list hydration lacks selected bounded Flex snapshot: ${marker}`);
  }
  if (hydrate.includes("resolve_topic_metadata_with_schema(") || hydrate.includes("resolve_attached_payloads(") || hydrate.includes("flex::")) {
    fail(`${paths.topicService}: topic list hydration bypasses the selected Flex participant`);
  }

  if (!compatibility.includes("bounded_forum_read_limit")) {
    fail(`${paths.compatibility}: topic/reply compatibility APIs are not capped`);
  }
  for (const token of [
    "MAX_FORUM_READ_LIMIT",
    "bounded_forum_read_limit(Some(per_page))",
    "list_paginated_with_locale_fallback",
  ]) {
    if (!categoryOwner.includes(token)) {
      fail(`${paths.categoryOwner}: missing bounded category token ${token}`);
    }
  }
  if (!servicesRegistry.includes("mod category;") && !servicesRegistry.includes("mod category {")) {
    fail(`${paths.servicesRegistry}: raw category persistence module must stay private`);
  }
  if (!servicesRegistry.includes("pub use category_owner::CategoryService;")) {
    fail(`${paths.servicesRegistry}: bounded category owner is not the public export`);
  }
  if (servicesRegistry.includes("pub mod category;") || servicesRegistry.includes("pub mod category {")) {
    fail(`${paths.servicesRegistry}: raw category persistence module is publicly reachable`);
  }

  for (const [path, source] of [
    [paths.topicDto, topicDto],
    [paths.replyDto, replyDto],
  ]) {
    if (!source.includes("deserialize_forum_read_limit")) {
      fail(`${path}: external page size is not bounded during deserialization`);
    }
  }

  console.log(
    "forum read-model static verification passed (3 bounded cursor models, max 100; topic custom-field hydration uses bounded Flex batch reads)",
  );
}

function run(label, command, commandArgs) {
  console.log(`\n==> ${label}`);
  const executable =
    process.platform === "win32" && command === "cargo" ? "cargo.exe" : command;
  const result = spawnSync(executable, commandArgs, {
    cwd: process.cwd(),
    env: process.env,
    stdio: "inherit",
  });
  if (result.error) fail(`${label}: ${result.error.message}`);
  if (result.status !== 0) fail(`${label}: exited with status ${result.status}`);
}

verifyStatic();
if (staticOnly) process.exit(0);

run("forum read-model unit and SQLite tests", "cargo", [
  "test",
  "-p",
  "rustok-forum",
  "--test",
  "read_model_cursor_sqlite",
]);

if (
  (process.env.RUSTOK_FORUM_TEST_DATABASE_URL ?? process.env.DATABASE_URL ?? "").startsWith(
    "postgres",
  )
) {
  run("forum read-model PostgreSQL tests", "cargo", [
    "test",
    "-p",
    "rustok-forum",
    "--test",
    "read_model_cursor_postgres",
    "--",
    "--nocapture",
    "--test-threads=1",
  ]);
}

console.log("\nforum read-model verification passed");
