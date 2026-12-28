import fs from "node:fs";

const read = (path) => fs.readFileSync(path, "utf8");
const mustContain = (text, needle, label) => {
  if (!text.includes(needle)) {
    throw new Error(`${label} is missing: ${needle}`);
  }
};
const mustNotContain = (text, needle, label) => {
  if (text.includes(needle)) {
    throw new Error(`${label} must not contain: ${needle}`);
  }
};

const route = read("crates/modules/rustok-forum/src/services/topic_route.rs");
const owner = read("crates/modules/rustok-forum/src/services/topic_owner.rs");
const facade = read("crates/modules/rustok-forum/src/services/topic_facade.rs");
const contract = JSON.parse(
  read("crates/modules/rustok-forum/contracts/forum-topic-slug-rename-owner.json"),
);
const test = read("crates/modules/rustok-forum/tests/topic_slug_rename_sqlite.rs");
const api = read("crates/modules/rustok-forum/CRATE_API.md");

if (contract.task !== "FORUM-24D") {
  throw new Error("FORUM-24D contract task drifted");
}
if (contract.transaction.single_commit !== true) {
  throw new Error("slug rename must remain atomic");
}
if (contract.storage_binding !== "StorageScope" ||
    contract.replay.changed !== false || contract.replay.alias_id !== null ||
    contract.replay.publishes_topic_projection_invalidation !== false) {
  throw new Error("slug rename must use admitted storage and preserve replay");
}
if (contract.resolution.deleted_topic !== "gone") {
  throw new Error("deleted self-target alias behavior must remain explicit");
}

mustContain(route, "pub struct RenameForumTopicSlugInput", "rename input");
mustContain(route, "pub struct ForumTopicSlugRenameResult", "rename result");
mustContain(
  route,
  "pub(crate) async fn rename_topic_slug_in_tx",
  "route owner rename helper",
);
mustContain(route, "lock_topic_route_for_rename_in_tx", "localized route lock");
mustContain(route, "record_redirect_alias_in_tx(", "immutable alias delegation");
mustContain(route, '"Topic slug changed"', "stable alias reason");
mustContain(
  route,
  "canonical_descriptor_with_locale_fallback",
  "merged rename fallback",
);
mustContain(
  route,
  "ForumTopicRouteDisposition::Gone",
  "deleted rename alias resolution",
);

mustContain(owner, "pub async fn rename_slug(", "topic owner command");
mustContain(
  owner,
  "ForumTopicRouteService::rename_topic_slug_in_tx(",
  "topic owner route delegation",
);
mustContain(
  owner,
  "publish_forum_topic_projection_in_tx(",
  "topic projection invalidation",
);
mustNotContain(owner, "INSERT INTO forum_topic_route_aliases", "topic owner");
mustContain(facade, "pub async fn rename_slug(", "public owner facade");

for (const [source, signature] of [
  [facade, "pub async fn rename_slug("],
  [owner, "pub async fn rename_slug("],
  [route, "pub(crate) async fn rename_topic_slug_in_tx("],
]) {
  const start = source.indexOf(signature);
  const command = source.slice(start, source.indexOf("\n    }", start));
  mustContain(command, "storage: StorageScope", signature);
  mustNotContain(command, "tenant_id", signature);
}
mustContain(owner, "begin_storage_write(&self.db).await?", "scoped writer transaction");
mustContain(owner, "ForumTopicRouteService::rename_topic_slug_in_tx(&txn, storage,", "bound alias writer");
mustContain(owner, "if result.changed {", "projection invalidation gate");
mustContain(route, "ON CONFLICT ({PARTITION}, locale, short_id, slug) DO NOTHING", "partitioned alias identity");

mustContain(test, "RenameForumTopicSlugInput", "SQLite rename input");
mustContain(test, "assert!(!replay.changed)", "exact replay assertion");
mustContain(test, "Err(ForumError::TopicNotFound(id)) if id == topic_id", "foreign scope denial");
mustContain(test, '"Topic slug changed"', "alias reason assertion");
mustContain(
  test,
  "ForumTopicRouteDisposition::Gone",
  "deleted old route assertion",
);
for (const marker of ["TopicService::rename_slug", "Topic slug changed", "immutable", "edit window"]) {
  mustContain(api, marker, "canonical slug rename contract");
}

console.log("FORUM-24D topic slug rename owner source contract is present");
