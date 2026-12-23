#!/usr/bin/env node

import fs from "node:fs";

function read(path) {
  return fs.readFileSync(path, "utf8");
}

function requireContains(text, needle, message) {
  if (!text.includes(needle)) throw new Error(message);
}

function requireAbsent(text, needle, message) {
  if (text.includes(needle)) throw new Error(message);
}

const appCargo = read("apps/storefront/Cargo.toml");
const appBuild = read("apps/storefront/build.rs");
const appModules = read("apps/storefront/src/modules/mod.rs");
const composition = read("apps/storefront/src/modules/forum_reactions_composition.rs");
const forumCargo = read("crates/modules/rustok-forum/Cargo.toml");
const forumStorefrontCargo = read("crates/modules/rustok-forum/storefront/Cargo.toml");
const forumStorefrontLib = read("crates/modules/rustok-forum/storefront/src/lib.rs");
const forumTransport = read("crates/modules/rustok-forum/storefront/src/transport/mod.rs");
const contract = JSON.parse(
  read("apps/storefront/contracts/forum-topic-reactions-composition.json"),
);

requireContains(
  appCargo,
  'rustok-reactions-storefront = { path = "../../crates/modules/rustok-reactions/storefront", default-features = false, optional = true }',
  "Storefront host must own the optional Reactions presentation dependency",
);
requireContains(
  appCargo,
  '"rustok-reactions-storefront/ssr"',
  "Storefront SSR composition must enable the Reactions presentation SSR feature",
);
requireContains(
  appBuild,
  'entry.slug == "forum"',
  "Generated Forum mounting must route through the storefront host composition",
);
requireContains(
  appBuild,
  'crate::modules::ForumStorefrontComposition',
  "Generated Forum mounting must use the host-owned Forum composition component",
);
requireContains(
  appModules,
  "forum_reactions_composition",
  "Storefront host must register the Forum/Reactions composition module",
);
requireContains(
  forumStorefrontLib,
  "fetch_storefront_topic_current_revision",
  "Forum storefront must expose the neutral current-revision fact for host extensions",
);
requireContains(
  forumTransport,
  "pub async fn fetch_storefront_topic_current_revision",
  "Host extension fact must stay on the dual-path Forum storefront transport facade",
);
requireContains(
  composition,
  'use_is_module_enabled("reactions")',
  "Forum topic reaction composition must remain disabled when Reactions is disabled",
);
requireContains(
  composition,
  "forum_reactions_enabled_for_tenant",
  "Forum topic reaction composition must honor the Forum-specific Reactions setting",
);
requireContains(
  composition,
  "rustok_forum_storefront::forum_reactions_enabled_for_tenant",
  "Forum topic reaction composition must consume the Forum owner engagement policy",
);
requireContains(
  composition,
  'route.route_segment.as_deref() != Some(FORUM_ROUTE_SEGMENT)',
  "Topic reaction composition must run only on the Forum module route, never the shared home slot",
);
requireContains(
  composition,
  'query_value("topic")',
  "Topic reaction composition must consume the shared route-query helper for an explicit topic",
);
requireContains(
  composition,
  "fetch_storefront_topic_current_revision",
  "Host composition must consume the generic Forum storefront revision facade",
);
requireContains(
  composition,
  'ReactionSubjectUiRef::new(\n                            "forum",\n                            "topic"',
  "Only the host render may construct the neutral Forum topic Reactions subject",
);
requireContains(
  composition,
  'data-storefront-composition="forum-topic-reactions"',
  "Topic host composition must keep its explicit source marker",
);
requireContains(
  composition,
  "reply_id.is_none().then_some(topic_id).flatten()",
  "A selected reply must suppress the topic bar so the host never mounts two ambiguous Reactions controls",
);
requireContains(
  composition,
  "<ReactionBar subject />",
  "Host composition must render the separate module-owned Reactions control",
);

for (const forbidden of [
  "LocalResource",
  "TenantService",
  "useReactions",
  "forumStorefrontTopicCurrentRevision",
  "GraphqlRequest",
  "reactionSnapshot",
  "applyReaction",
  "forum-topic-reactions-unavailable",
  "Reactions are temporarily unavailable for this topic.",
]) {
  requireAbsent(
    composition,
    forbidden,
    `Host composition must use owner facades and must not duplicate Reactions transport/presentation: ${forbidden}`,
  );
}
for (const cargo of [forumCargo, forumStorefrontCargo]) {
  requireAbsent(
    cargo,
    "rustok-reactions-storefront",
    "Forum owner/storefront packages must not depend on Reactions presentation",
  );
}
// Forum's backend implements the registered Reactions subject provider against
// its contract-only API. The Forum UI package must remain independent.
requireAbsent(
  forumStorefrontCargo,
  "rustok-reactions =",
  "Forum storefront must not depend on the Reactions owner",
);
requireContains(
  forumCargo,
  "rustok-reactions-ports = { workspace = true, optional = true }",
  "Forum's subject-provider dependency must remain optional and portable",
);
requireContains(
  forumCargo,
  "rustok-reactions-embedded = { workspace = true, optional = true }",
  "Forum must register native providers through the composition support package",
);
requireAbsent(
  forumCargo,
  "rustok-reactions =",
  "Forum must not link the Reactions owner",
);

if (contract.owner !== "apps/storefront host composition") {
  throw new Error("Forum/Reactions topic composition must remain host-owned");
}
if (!contract.degraded_behavior.includes("home Forum slot never activates topic Reactions from a shared topic query parameter")) {
  throw new Error("Composition contract must keep the home Forum slot isolated from topic query collisions");
}
if (!contract.degraded_behavior.includes("Forum revision lookup failure renders no host-owned Reactions error UI")) {
  throw new Error("Composition contract must keep Reactions failure presentation out of the host");
}
if (!contract.forbidden.includes("per-visible-reply reaction revision fan-out")) {
  throw new Error("Topic composition contract must keep reply-list fan-out forbidden");
}

console.log("forum topic Reactions storefront host composition ownership: ok");
