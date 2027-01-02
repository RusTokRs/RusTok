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
  if (text.includes(marker)) throw new Error(`${label}: forbidden ${marker}`);
}

const owner = read("crates/modules/rustok-forum/src/services/member_card.rs");
const userStats = read("crates/modules/rustok-forum/src/services/user_stats.rs");
const graphql = read("crates/modules/rustok-forum/src/graphql/member_card_query.rs");
const storefrontCargo = read("crates/modules/rustok-forum/storefront/Cargo.toml");
const storefrontModel = read("crates/modules/rustok-forum/storefront/src/model.rs");
const storefrontUi = read("crates/modules/rustok-forum/storefront/src/ui/leptos.rs");
for (const marker of [
  "pub const MAX_FORUM_MEMBER_CARD_USER_IDS: usize = 100",
  "pub use rustok_profiles_ports::ProfileSummaryAudience;",
  "validate_audience(audience)",
  "Some(publication.requested())",
  "Some(publication.default_locale())",
  "pub struct ForumMemberStats",
  "pub struct ForumMemberCard",
  "pub struct ForumMemberCardService",
  "pub fn normalize_user_ids(user_ids: &[Uuid])",
  "pub async fn read_for_audience(",
  "async fn compose_admitted_profiles(",
  "runtime.shared_get::<Arc<dyn ProfileSummaryReader>>()",
  ".find_profile_summaries(",
  "profile.user_id == *user_id",
  "rows::<forum_user_stat::Entity>()",
  "storage: StorageScope",
  "forum_user_stat::Column::UserId.is_in(visible_user_ids.clone())",
  "stats.remove(&user_id).unwrap_or_default()",
  "error.code()",
  "ProfileSummaryReadError::Unavailable",
]) need(owner, marker, "FORUM-15C owner service");

const presentationIndex = owner.indexOf(".find_profile_summaries(");
const visibleIndex = owner.indexOf("profile.user_id == *user_id");
const statsIndex = owner.indexOf("rows::<forum_user_stat::Entity>()");
if (!(presentationIndex >= 0 && visibleIndex > presentationIndex && statsIndex > visibleIndex)) {
  failures.push("FORUM-15C Profiles admission must precede Forum statistics access");
}

// The admission entrypoint is crate-private on purpose: the transport must reach statistics only
// through it, and the owner must not grow a second profile or social-graph composition path.
for (const marker of [
  "pub async fn compose_admitted_profiles(",
  "pub fn compose_admitted_profiles(",
  "ProfileService::new(",
  "ProfilePresentationService::for_audience(",
  "pub(crate) async fn compose_admitted_profiles(",
  "rustok_profiles::entities",
  "SocialGraphService::new",
  "PROFILES_PRESENTATION_FAILED",
]) forbid(owner, marker, "FORUM-15C owner boundary");

// The member-card owner is a path module of `user_stats`, re-exported by name; the crate root and the
// GraphQL surface both see the same names.
need(userStats, '#[path = "member_card.rs"]', "FORUM-15C user-stats wiring");
need(userStats, "pub use member_card_file::{", "FORUM-15C user-stats re-export");


if (failures.length > 0) {
  console.error("Forum FORUM-15C member-card owner service source failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Forum FORUM-15C member-card owner service source: ok");
