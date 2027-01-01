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
  services: "crates/modules/rustok-forum/src/services/mod.rs",
  categoryFacade: "crates/modules/rustok-forum/src/services/category_owner.rs",
  topicRaw: "crates/modules/rustok-forum/src/services/topic.rs",
  topicFacade: "crates/modules/rustok-forum/src/services/topic_facade.rs",
  replyFacade: "crates/modules/rustok-forum/src/services/reply_facade.rs",
};

const source = Object.fromEntries(Object.entries(files).map(([key, path]) => [key, read(path)]));

for (const marker of [
  'mod category_owner;',
  'mod topic;',
  'mod topic_facade;',
]) need(source.services, marker, "services module graph");
forbid(
  source.services,
  'include!("category_locale_enumeration.rs");',
  "services module graph must retire legacy category locale enumeration",
);

for (const marker of [
  "MAX_FORUM_CATEGORY_LOCALE_ENUMERATION_IDS: usize = 512",
  "pub async fn available_locales_for_categories(",
  "security.is_public_read()",
  "authenticated operator context",
  "Action::Manage",
  "storage: StorageScope",
  ".taxonomy_port",
  "!seen.insert(*category_id)",
  ".rows::<forum_category::Entity>()",
  ".load_scoped_categories(",
  "projection.available_locales",
  "Taxonomy Category projection is missing",
  "has no Taxonomy-owned locale translation",
  "Taxonomy Category",
]) need(source.categoryFacade, marker, "category Taxonomy locale API");
for (const marker of [
  "forum_category_translation",
  "load_translations_map_for_categories",
  "available_locales_from(",
  "resolve_by_locale_with_fallback",
  "self.inner.available_locales_for_categories",
]) forbid(source.categoryFacade, marker, "category Taxonomy locale API");

const topicLocaleRaw = source.topicRaw.slice(
  source.topicRaw.indexOf("pub const MAX_FORUM_TOPIC_LOCALE_ENUMERATION_IDS"),
  source.topicRaw.indexOf("\n    pub", source.topicRaw.indexOf("pub(crate) async fn available_locales_for_topics(") + 1),
);
const topicLocaleFacade = source.topicFacade.slice(
  source.topicFacade.indexOf("pub const MAX_FORUM_TOPIC_LOCALE_ENUMERATION_IDS"),
);
for (const marker of [
  "MAX_FORUM_TOPIC_LOCALE_ENUMERATION_IDS: usize = 512",
  "pub(crate) async fn available_locales_for_topics(",
  "Action::Manage",
  "storage: StorageScope",
  ".rows::<forum_topic::Entity>()",
  "load_translations_map_for_topics",
  "available_locales_from(",
  "has no stored locale translation",
]) need(topicLocaleRaw, marker, "topic raw locale API");
for (const marker of [
  "resolve_by_locale_with_fallback",
  ".get_with_locale_fallback(",
  "VoteService",
  "SubscriptionService",
  "Serialize",
  "Deserialize",
]) forbid(topicLocaleRaw, marker, "topic raw locale API");

for (const marker of [
  "MAX_FORUM_TOPIC_LOCALE_ENUMERATION_IDS",
  "pub async fn available_locales_for_topics(",
  "security.is_public_read()",
  "authenticated operator context",
  "Action::Manage",
  ".available_locales_for_topics(",
]) need(topicLocaleFacade, marker, "topic facade locale API");
for (const marker of ["sea_orm", "crate::entities", "::Entity::find()", "Serialize", "Deserialize"]) {
  forbid(topicLocaleFacade, marker, "topic facade locale API");
}


for (const retired of ["forum_category_taxonomy_binding::Entity::find()"]) {
  forbid(
    source.categoryFacade,
    retired,
    "category locale API must read Taxonomy-owned copy instead of the retired binding join",
  );
}

if (failures.length > 0) {
  console.error("Forum category/topic locale enumeration ownership source failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Forum category/topic locale enumeration ownership source: ok");
