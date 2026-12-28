#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

const paths = {
  route: "crates/modules/rustok-forum/src/services/category_route.rs",
  retiredAlias: "crates/modules/rustok-forum/src/services/category_route_alias.rs",
  owner: "crates/modules/rustok-forum/src/services/category_owner.rs",
  writer: "crates/modules/rustok-forum/src/services/category.rs",
  graphql: "crates/modules/rustok-forum/src/graphql/mutation.rs",
  contract: "crates/modules/rustok-forum/contracts/forum-category-slug-alias-owner.json",
  forumPort: "crates/modules/rustok-forum/src/ports/taxonomy.rs",
  forumSync: "crates/modules/rustok-forum/src/services/category_taxonomy_sync.rs",
  taxonomyLookup: "crates/modules/rustok-taxonomy/src/module_term_lookup.rs",
  taxonomySync: "crates/modules/rustok-taxonomy/src/owner_category_route_sync.rs",
  migration:
    "crates/modules/rustok-forum/src/migrations/m20260806_000026_add_forum_category_route_aliases.rs",
  migrationsMod: "crates/modules/rustok-forum/src/migrations/mod.rs",
  contractTest: "crates/modules/rustok-forum/tests/category_slug_alias_contract.rs",
  ownedAliasTest:
    "crates/modules/rustok-forum/tests/category_taxonomy_owned_alias_history.rs",
};

function read(relativePath) {
  const absolutePath = path.join(repoRoot, relativePath);
  if (!existsSync(absolutePath)) {
    failures.push(`${relativePath}: expected file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

// A marker may be a string or a regular expression, so a rule can describe an operation instead of
// one formatting or SQL spelling of it.
function matchesMarker(content, marker) {
  return marker instanceof RegExp ? marker.test(content) : content.includes(marker);
}

function requireText(content, marker, label) {
  if (!matchesMarker(content, marker)) failures.push(`${label}: missing ${marker}`);
}

function forbidText(content, marker, label) {
  if (matchesMarker(content, marker)) failures.push(`${label}: forbidden ${marker}`);
}

const source = Object.fromEntries(
  Object.entries(paths)
    .filter(([key]) => key !== "retiredAlias")
    .map(([key, value]) => [key, read(value)]),
);

if (existsSync(path.join(repoRoot, paths.retiredAlias))) {
  failures.push(`${paths.retiredAlias}: legacy runtime alias helper must be retired`);
}

// Keep the historical migration available for installations upgrading through
// the old Forum-owned route schema. Runtime ownership is checked separately.
for (const marker of [
  "CREATE TABLE IF NOT EXISTS forum_category_route_aliases",
  "UNIQUE (tenant_id, locale, slug)",
  "FOREIGN KEY (tenant_id, category_id)",
]) {
  requireText(source.migration, marker, paths.migration);
}
requireText(
  source.migrationsMod,
  "m20260806_000026_add_forum_category_route_aliases",
  paths.migrationsMod,
);

for (const marker of [
  "Arc<dyn ForumTaxonomyPort>",
  ".load_scoped_categories(",
  ".resolve_category_route(",
  "pub alias_id: Option<Uuid>",
  "ensure_active_category",
]) {
  requireText(source.route, marker, paths.route);
}
// The retired shape resolved a route by reading the category/taxonomy binding table from Forum.
// The canonical contract is the opposite: `category_route.rs` goes through the Taxonomy owner port
// required above, `entities/mod.rs` declares no binding entity, and
// `verify-forum-taxonomy-category-binding.mjs` asserts the same retirement, so a runtime reference
// to that table is now the violation rather than the requirement.
for (const marker of [
  "category_route_alias.rs",
  "forum_category_route_aliases",
  "load_alias_route_candidates",
  "forum_category_taxonomy_binding",
  "rustok_taxonomy::",
]) {
  forbidText(source.route, marker, paths.route);
}

for (const marker of [
  /port\.sync_category_copy_in_tx\(\s*txn,\s*storage\.for_adapter\(\),/,
  "ForumTaxonomySyncCategoryInput {",
]) {
  requireText(source.forumSync, marker, paths.forumSync);
}
const writer = source.writer.split("impl CategoryProjectionOwnerService {")[1] ?? "";
const graphql = source.graphql.split("async fn create_forum_category(")[1]
  ?.split("async fn delete_forum_category(")[0] ?? "";
for (const marker of [
  "storage: StorageScope",
  "begin_storage_write(&self.db)",
  ".insert_legacy_on::<forum_category::Entity>",
  ".filter(storage.predicate::<forum_category::Entity>())",
  /upsert_category_topic_policy_in_tx\(\s*&txn,\s*storage,/,
  /taxonomy_sync::sync_category_copy_in_tx\(\s*&\*self\.port,\s*&txn,\s*storage,/,
]) {
  requireText(writer, marker, paths.writer);
}
for (const command of ["create", "update"]) {
  const body = writer.split(`async fn ${command}_with_topic_policy(`)[1]?.split("Ok(response)")[0] ?? "";
  const projection = body.indexOf(".project_command_response(");
  const commit = body.indexOf("txn.commit()");
  if (projection < 0 || commit <= projection) {
    failures.push(`${paths.writer}: ${command} must project the committed response inside the transaction`);
  }
}
forbidText(writer, "tenant_id", paths.writer);
requireText(graphql, "StorageScope::graphql(ctx, None)?", paths.graphql);
forbidText(graphql, "tenant_id", paths.graphql);
const contract = JSON.parse(source.contract);
if (contract.write_composition?.storage_binding !== "StorageScope" ||
    contract.write_composition?.response_projected_before_commit !== true ||
    contract.write_composition?.graphql_arguments?.createForumCategory?.join(",") !== "input" ||
    contract.write_composition?.graphql_arguments?.updateForumCategory?.join(",") !== "id,input") {
  failures.push(`${paths.contract}: category write arguments or storage binding drift`);
}
for (const marker of [
  "pub trait ForumTaxonomyPort",
  "async fn resolve_category_route(",
  "async fn sync_category_copy_in_tx(",
]) {
  requireText(source.forumPort, marker, paths.forumPort);
}
for (const marker of [
  "forum_category_route_aliases",
  "load_aliases_for_locale_in_tx",
  "rustok_taxonomy::",
]) {
  forbidText(source.forumSync, marker, paths.forumSync);
}
for (const marker of [
  "record_slug_rename_alias_in_tx(",
  "prepare_slug_rename_in_tx(",
  "ensure_current_route_key_available_in_tx(",
  "FORUM_CATEGORY_RENAMED_ROUTE_REASON",
]) {
  forbidText(source.owner, marker, paths.owner);
}

for (const marker of [
  "resolve_term_route_for_module(",
  "route_source_alias_id(",
]) {
  requireText(source.taxonomyLookup, marker, paths.taxonomyLookup);
}

for (const marker of [
  "taxonomy_term_alias::Entity::find()",
  "taxonomy_term_translation::Entity::find()",
  "aliases.extend(std::mem::take(&mut input.aliases))",
  "if previous_slug != next_slug",
  "aliases.insert(previous_slug)",
  "sync_module_category_in_tx(txn, tenant_id, input).await",
]) {
  requireText(source.taxonomySync, marker, paths.taxonomySync);
}

for (const marker of [
  "forum_route_reads_are_taxonomy_owned",
  "forum_category_writes_delegate_alias_history_to_taxonomy",
  "taxonomy_route_sync_preserves_and_extends_append_only_history",
]) {
  requireText(source.contractTest, marker, paths.contractTest);
}
for (const marker of [
  // The test drops the retired table to prove history survives without it; SeaORM-era SQL uses
  // `DROP TABLE IF EXISTS`, which the pinned spelling did not allow for.
  /DROP TABLE (?:IF EXISTS )?forum_category_route_aliases/,
  'slug: Some("help".to_string())',
  'slug: Some("assistance".to_string())',
  'resolve(storage, "en", "support", None)',
  'resolve(storage, "en", "help", None)',
]) {
  requireText(source.ownedAliasTest, marker, paths.ownedAliasTest);
}

for (const marker of [
  "async_graphql",
  "axum::",
  "#[server",
  "ForumCategoryAudienceVisibilityService",
  "ChannelService",
  "require_module_enabled",
  "StatusCode::",
]) {
  forbidText(source.route, marker, paths.route);
  forbidText(source.forumSync, marker, paths.forumSync);
  forbidText(source.taxonomySync, marker, paths.taxonomySync);
}

if (failures.length > 0) {
  console.error("forum category slug alias owner verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Forum category route port and Taxonomy alias owner source verification passed");
