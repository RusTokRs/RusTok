#!/usr/bin/env node

import fs from "node:fs";

function read(path) {
  return fs.readFileSync(path, "utf8");
}

const failures = [];

function requireText(text, marker, message) {
  if (!text.includes(marker)) failures.push(message);
}

function requireAbsent(text, marker, message) {
  if (text.includes(marker)) failures.push(message);
}

const storagePath = "crates/modules/rustok-forum/src/services/reply.rs";
const ownerPath = "crates/modules/rustok-forum/src/services/reply_owner.rs";
const facadePath = "crates/modules/rustok-forum/src/services/reply_facade.rs";

const storage = read(storagePath);
const owner = read(ownerPath);
const facade = read(facadePath);

for (const marker of [
  "pub(crate) const MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS: usize = 512;",
  "pub(crate) async fn available_locales_for_replies(",
  "enforce_scope(&security, Resource::ForumReplies, Action::Manage)?;",
  "storage: StorageScope",
  "reply_ids.len() > Self::MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS",
  "let mut seen = BTreeSet::new();",
  "!seen.insert(*reply_id)",
  ".rows::<forum_reply::Entity>()",
  ".filter(forum_reply::Column::Id.is_in(reply_ids.to_vec()))",
  "ForumError::ReplyNotFound(*reply_id)",
  "self.load_bodies_map(storage, reply_ids).await?",
  "available_locales_from(&bodies, |body| body.locale.as_str())",
  "result.push((*reply_id, locales));",
]) {
  requireText(storage, marker, `${storagePath}: missing ${marker}`);
}

const storageMethodStart = storage.indexOf(
  "    pub(crate) async fn available_locales_for_replies(",
);
const storageMethodEnd = storage.indexOf(
  "    pub(crate) async fn update_with_inline_relations(",
  storageMethodStart,
);
if (storageMethodStart < 0 || storageMethodEnd <= storageMethodStart) {
  failures.push(`${storagePath}: locale enumeration method boundary is invalid`);
}
const storageMethod = storage.slice(storageMethodStart, storageMethodEnd);

for (const forbidden of [
  "resolve_by_locale_with_fallback",
  "fallback_locale",
  "requested_locale",
  ".get(",
  "find_reply(",
  "VoteService",
  "SubscriptionService",
  "TransactionalEventBus",
]) {
  requireAbsent(
    storageMethod,
    forbidden,
    `${storagePath}: locale enumeration must remain exact/batched and side-effect free: ${forbidden}`,
  );
}

const awaitCount = storageMethod.split(".await?").length - 1;
if (awaitCount !== 2) {
  failures.push(
    `${storagePath}: locale enumeration should keep the bounded two-query shape, found ${awaitCount} awaited owner queries`,
  );
}

// The owner declares its own bound and delegates the query to the storage layer; the facade is what
// aliases `reply_owner::ReplyService::MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS`, so no second
// `reply::` alias may be pinned here.
for (const marker of [
  "pub(crate) const MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS: usize =",
  "self.inner\n            .available_locales_for_replies(storage, security, reply_ids)",
  "pub(crate) async fn available_locales_for_replies(",
  "enforce_scope(&security, Resource::ForumReplies, Action::Manage)?;",
  ".available_locales_for_replies(storage, security, reply_ids)",
]) {
  requireText(owner, marker, `${ownerPath}: missing owner delegation marker ${marker}`);
}

for (const marker of [
  "pub const MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS: usize =",
  "reply_owner::ReplyService::MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS;",
  "pub async fn available_locales_for_replies(",
  "if security.is_public_read()",
  "Forum reply locale enumeration requires an authenticated operator context",
  "enforce_scope(&security, Resource::ForumReplies, Action::Manage)?;",
  ".available_locales_for_replies(storage, security, reply_ids)",
]) {
  requireText(facade, marker, `${facadePath}: missing public owner marker ${marker}`);
}

const facadeMethodStart = facade.indexOf("    pub async fn available_locales_for_replies(");
const facadeMethodEnd = facade.indexOf("    pub async fn create(", facadeMethodStart);
if (facadeMethodStart < 0 || facadeMethodEnd <= facadeMethodStart) {
  failures.push(`${facadePath}: public locale enumeration method boundary is invalid`);
}
const facadeMethod = facade.slice(facadeMethodStart, facadeMethodEnd);
for (const forbidden of [
  "topic_category_is_visible",
  "for reply_id in reply_ids",
  "find_reply(",
  "forum_reply::Entity",
  "forum_reply_body::Entity",
]) {
  requireAbsent(
    facadeMethod,
    forbidden,
    `${facadePath}: public facade must reject public-read and delegate without per-reply probes: ${forbidden}`,
  );

}

if (failures.length > 0) {
  console.error("Forum source guard failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Forum FORUM-34E reply locale enumeration source: ok");
