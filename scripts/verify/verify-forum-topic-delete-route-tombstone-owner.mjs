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

const owner = read("crates/modules/rustok-forum/src/services/topic_owner.rs");
const route = read("crates/modules/rustok-forum/src/services/topic_route.rs");
const contract = JSON.parse(
  read("crates/modules/rustok-forum/contracts/forum-topic-delete-route-tombstone-owner.json"),
);
const test = read("crates/modules/rustok-forum/tests/topic_delete_route_tombstone_sqlite.rs");
const mergeRegression = read("crates/modules/rustok-forum/tests/topic_merge_route_alias_sqlite.rs");
const docs = read("crates/modules/rustok-forum/docs/README.md");

if (contract.task !== "FORUM-24C") {
  throw new Error("FORUM-24C contract task drifted");
}
if (contract.owner.same_transaction !== true) {
  throw new Error("delete tombstones must remain in the owner transaction");
}
if (contract.existing_history.merged_source_delete_keeps_redirect !== true) {
  throw new Error("merged-source redirect preservation must remain explicit");
}

mustContain(
  owner,
  "ForumTopicRouteService::record_delete_tombstones_in_tx(",
  "topic delete owner delegation",
);
mustContain(owner, "FORUM_TOPIC_DELETED_ROUTE_REASON", "stable delete reason");
mustContain(owner, "mark_topic_thread_deleted_in_tx(&txn, tenant_id, topic_id).await?", "thread tombstone write");
if (
  owner.indexOf("record_delete_tombstones_in_tx") >
  owner.indexOf("mark_topic_thread_deleted_in_tx(&txn, tenant_id, topic_id).await?")
) {
  throw new Error("route tombstones must be recorded before thread soft-delete");
}
mustNotContain(owner, "INSERT INTO forum_topic_route_aliases", "topic delete owner");

mustContain(
  route,
  "pub(crate) async fn record_delete_tombstones_in_tx",
  "route owner batch helper",
);
mustContain(route, "StoredRouteDisposition::Redirect => {}", "redirect preservation");
mustContain(route, "StoredRouteDisposition::Gone", "gone idempotency");
mustContain(route, "Self::record_gone_alias_in_tx(", "gone insertion delegation");
mustContain(route, "load_topic_translation_routes_in_tx", "localized route source");

mustContain(test, "ForumTopicRouteDisposition::Gone", "gone resolution assertion");
mustContain(test, '"Topic deleted"', "fixed reason assertion");
mustContain(test, "target_topic_id", "null target assertion");
mustContain(
  mergeRegression,
  ".delete(tenant_id, source_topic_id, admin)",
  "merged-source delete regression",
);
mustContain(
  mergeRegression,
  "ForumTopicRouteDisposition::Redirect",
  "merged-source redirect regression",
);
mustContain(docs, "FORUM-24C records immutable localized", "canonical documentation");
mustContain(test, "repeated_delete_captures_current_visibility_and_keeps_old_generation", "repeated delete regression");
mustContain(mergeRegression, "restored_topic_can_rename_and_merge_without_rewriting_delete_history", "restore and merge regression");

console.log("FORUM-24C delete route tombstone source contract is present");
