#!/usr/bin/env node

import fs from "node:fs";

function read(path) {
  return fs.readFileSync(path, "utf8");
}

function need(text, marker, label) {
  if (!text.includes(marker)) throw new Error(`${label}: missing ${marker}`);
}

function forbid(text, marker, label) {
  if (text.includes(marker)) throw new Error(`${label}: forbidden ${marker}`);
}

const root = "crates/modules/rustok-forum/src/graphql";
const query = read(`${root}/query_runtime.rs`);
const mutation = read(`${root}/mutation.rs`);
const commands = read(`${root}/content_commands.rs`);
const authors = read(`${root}/author_profiles.rs`);
const runtime = read(`${root}/runtime_data.rs`);
const types = read(`${root}/types.rs`);
const privacy = read("crates/modules/rustok-profiles/src/privacy.rs");
const hostPolicy = read("apps/server/src/graphql/profile_summary_policy.rs");

need(query, "load_author_profiles_map(", "Forum query author composition");
need(query, "let default_locale = rustok_api::PLATFORM_FALLBACK_LOCALE;", "Forum independent query fallback");
need(query, "let default_locale = publication.default_locale();", "Forum scoped query fallback");
forbid(query, "tenant.default_locale", "Forum query cannot use Tenant locale");
need(authors, "storage: rustok_api::StorageScope", "Forum author admitted binding");
need(mutation, "load_mutation_author_profile(", "Forum mutation author composition");
need(commands, "load_mutation_author_profile(", "Forum quoted-content command author composition");
need(types, "use rustok_profiles_ports::GqlProfileSummary;", "Forum schema contract");
need(runtime, "inputs.shared_get::<Arc<dyn ProfileSummaryReader>>()", "Forum deployment binding");
need(runtime, "self.profile_summary_reader.as_deref()", "Forum reader binding");

for (const marker of [
  "runtime.profile_summary_reader()",
  ".data_opt::<ProfileSummaryAudience>()",
  ".unwrap_or(ProfileSummaryAudience::Anonymous)",
  ".find_profile_summaries(",
  ".collect::<BTreeSet<_>>()",
  "summaries.remove(&user_id)",
  "summary.user_id != user_id",
  "ForumError::capability_failure(",
  "returning the command result",
]) need(authors, marker, "Forum author presentation port");

for (const source of [query, mutation, commands, authors, types]) {
  for (const marker of [
    "rustok_profiles::",
    "ProfileService::new",
    "ProfilePresentationService::new",
    "ProfileSummaryLoader",
    "ProfilePrivacyService::new",
    "entities::profile::Entity",
  ]) forbid(source, marker, "Forum GraphQL author presentation must not bypass the port");
}

need(privacy, "pub use crate::api::ProfileSummaryAudience as ProfileAccessAudience;", "Profiles host audience identity");
need(hostPolicy, "request.data.insert(audience);", "Profiles request audience binding");
need(hostPolicy, "TrustedService { actor_id: None }", "Profiles service principals do not claim ownership");

console.log("Forum GraphQL author presentation port source verification passed.");
