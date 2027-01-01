#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..", "..");
const read = (relativePath) => fs.readFileSync(path.join(root, relativePath), "utf8");
const failures = [];

const evidence = JSON.parse(
  read("crates/modules/rustok-pages/contracts/evidence/pages-public-list-locale-fallback-source.json"),
);
const owner = read("crates/modules/rustok-pages/src/services/page/read.rs");
const nativeAdapter = read(
  "crates/modules/rustok-pages/storefront/src/transport/native_server_adapter.rs",
);
const graphql = read("crates/modules/rustok-pages/src/graphql/query.rs");
const regression = read("crates/modules/rustok-pages/tests/page_locale_fallback.rs");
const cacheGuard = read(
  "crates/modules/rustok-pages/scripts/verify/verify-pages-native-storefront-cache.mjs",
);
const serverFnGuard = read(
  "crates/modules/rustok-pages/scripts/verify/verify-pages-native-storefront-server-fn.mjs",
);
const channelGuard = read(
  "crates/modules/rustok-pages/scripts/verify/verify-pages-native-storefront-channel-admission.mjs",
);
const localPlan = read("crates/modules/rustok-pages/docs/implementation-plan.md");

const need = (text, marker, label) => {
  if (!text.includes(marker)) failures.push(`${label}: missing ${marker}`);
};
const forbid = (text, marker, label) => {
  if (text.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
};
const ordered = (text, markers, label) => {
  let previous = -1;
  for (const marker of markers) {
    const index = text.indexOf(marker, previous + 1);
    if (index < 0) {
      failures.push(`${label}: missing or out of order ${marker}`);
      return;
    }
    previous = index;
  }
};
const between = (text, start, end, label) => {
  const from = text.indexOf(start);
  if (from < 0) {
    failures.push(`${label}: missing start ${start}`);
    return "";
  }
  const to = text.indexOf(end, from + start.length);
  if (to < 0) {
    failures.push(`${label}: missing end ${end}`);
    return "";
  }
  return text.slice(from, to);
};

if (evidence.format !== "pages_public_list_locale_fallback_source_v1") {
  failures.push(`evidence format mismatch: ${evidence.format}`);
}
if (evidence.status !== "pages_public_list_locale_fallback_source_unvalidated") {
  failures.push(`evidence status mismatch: ${evidence.status}`);
}
if (!Array.isArray(evidence.execution) || evidence.execution.length !== 0) {
  failures.push("source evidence execution must remain empty");
}
for (const [key, value] of Object.entries(evidence.validation ?? {})) {
  if (value !== false) failures.push(`validation.${key} must remain false`);
}
for (const key of [
  "owner_explicit_fallback_method_added",
  "explicit_fallback_locale_normalized",
  "public_list_translation_uses_requested_tenant_platform_chain",
  "legacy_public_list_method_preserved",
  "authenticated_list_behavior_preserved",
  "native_selected_detail_and_list_share_tenant_fallback",
  "native_tenant_context_uses_tenant_default_locale",
  "native_locale_rejects_secondary_tenant_lookup",
  "blank_tenant_default_uses_platform_fallback",
  "graphql_public_detail_and_list_share_tenant_fallback",
  "channel_visibility_filter_preserved",
  "native_cache_variant_already_binds_fallback_locale",
  "focused_sqlite_regression_added",
  "retained_native_cache_guard_updated",
  "retained_native_server_fn_guard_updated",
  "retained_channel_admission_guard_updated",
  "production_pages_read_behavior_changed",
  "production_native_storefront_behavior_changed",
  "production_graphql_public_list_behavior_changed"
]) {
  if (evidence.source_contract?.[key] !== true) {
    failures.push(`source_contract.${key} must be true`);
  }
}
for (const key of [
  "production_page_builder_behavior_changed",
  "database_schema_changed",
  "migration_changed",
  "dto_changed",
  "graphql_schema_changed",
  "public_route_changed",
  "cache_key_policy_changed",
  "cache_ttl_changed",
  "event_delivery_changed",
  "optional_event_infrastructure_changed",
  "ffa_promoted",
  "fba_promoted"
]) {
  if (evidence.source_contract?.[key] !== false) {
    failures.push(`source_contract.${key} must be false`);
  }
}

const legacyPublicList = between(
  owner,
  "pub async fn list_public_visible(",
  "#[instrument(skip(self))]\n    pub async fn list_public_visible_with_locale_fallback(",
  "legacy public list wrapper",
);
ordered(
  legacyPublicList,
  [
    "self.list_public_visible_with_locale_fallback(tenant_id, filter, None, channel_slug)",
    ".await"
  ],
  "legacy public list compatibility",
);

const fallbackPublicList = between(
  owner,
  "pub async fn list_public_visible_with_locale_fallback(",
  "async fn page_list_from_select(",
  "fallback-aware public list owner",
);
ordered(
  fallbackPublicList,
  [
    "let locale = filter",
    "let locale = normalize_locale(&locale)?",
    "let fallback_locale = fallback_locale.map(normalize_locale).transpose()?",
    "apply_public_page_channel_filter(select, tenant_id, channel_slug)",
    "self.page_list_from_select(",
    "fallback_locale"
  ],
  "fallback-aware public list ordering",
);

const listMapper = between(
  owner,
  "async fn page_list_from_select(",
  "pub(super) async fn find_page(",
  "page list mapping",
);
ordered(
  listMapper,
  [
    "fallback_locale: Option<String>",
    "resolve_translation_record(&translations, locale, fallback_locale)",
    "title: resolved.translation.map",
    "slug: resolved.translation.map"
  ],
  "requested tenant platform locale resolution",
);

const nativeBody = between(
  nativeAdapter,
  "async fn storefront_pages_native(",
  '#[cfg(not(feature = "ssr"))]',
  "native storefront body",
);
const policy = read("crates/modules/rustok-pages/src/publication_locales.rs");
const artifact = read("crates/modules/rustok-pages/src/services/page_builder_artifact.rs");
const rest = read("crates/modules/rustok-pages/src/controllers/mod.rs");
for (const source of [nativeBody, graphql, rest]) {
  forbid(source, "tenant.default_locale.as_str()", "no Tenant fallback in mounted Pages");
  forbid(source, "tenant_context.default_locale", "no Tenant fallback in mounted Pages");
}
ordered(nativeBody, [
  ".for_request_or_selected(",
  "PagePublicationLocales::from_request(",
  "let requested_locale = locales.requested()",
  "let fallback_locale = locales.default_locale()",
  ".with_publication_locales(&locales)",
  ".get_public_by_slug_with_locale_fallback(",
  ".with_publication_locales(Some(&locales))",
  ".load_public_bound_artifact_with_fallback(",
  ".list_public_visible_with_locale_fallback(",
], "native detail/list bounded locale parity");
ordered(policy, [
  "(Some((id, slug)), Some(proof))",
  ".verify_scope(tenant_id, id, Some(slug))",
  "if !proof.is_active",
  "proof.configuration.policy.clone()",
], "exact selected Channel proof");
need(policy, "_ => return Err(unavailable())", "withdrawn and foreign scope fail closed");
const neutralPolicy = read("crates/libs/rustok-api/src/locale/site_admission.rs");
need(policy, "self.policy.exact_candidates(locale)", "one neutral fallback implementation");
need(neutralPolicy, "self.fallbacks.get(cursor)", "configured fallback chain");
need(neutralPolicy, "if !self.admits(requested.as_str())", "disabled tag cannot expand");
forbid(policy, "build_locale_candidates", "no extended fallback language");
ordered(fallbackPublicList, [
  "policy.verify_scope(tenant_id, channel_slug)?",
  "let candidates = policy.candidates(&locale)",
  "Column::Locale.is_in(candidates)",
  "select = select.filter(page::Column::Id.in_subquery(ids))",
  "self.page_list_from_select(",
], "candidate membership before pagination");
need(owner, "translations.retain(|entry| policy.admits(&entry.locale))", "public inventory filters disabled translations");
need(artifact, "return Ok(Some(policy.candidates(locale)))", "artifact binding exact candidates");
const graphqlListResolver = between(graphql, "async fn pages(", "let requested_limit = filter.per_page;", "GraphQL public list resolver");
ordered(graphqlListResolver, [
  "if is_public_request(ctx)",
  "publication_locales(ctx, filter.locale.as_deref())?",
  "let locale = locales.requested()",
  "return list_public_visible_pages(",
  "locale: Some(locale)",
  "&locales",
], "GraphQL selected locale before list");
const graphqlPublicList = between(graphql, "async fn list_public_visible_pages(", "fn pages_channel_availability(", "GraphQL public list helper");
ordered(graphqlPublicList, [
  ".with_publication_locales(locales)",
  ".list_public_visible_with_locale_fallback(",
  "Some(locales.default_locale())",
  "public_channel_slug",
], "GraphQL public list exact policy");
need(graphql, "ctx.data_opt::<rustok_channel_ports::ChannelLocaleProjection>()", "GraphQL uses exact host proof");
need(rest, "publication: Option<Extension<rustok_channel_ports::ChannelLocaleProjection>>", "REST uses exact host proof");
const actual = read("crates/modules/rustok-pages/tests/public_page_landing_graphql_sqlite.rs");
need(actual, "public_pages_never_deliver_disabled_channel_languages", "actual scoped regression");
for (const marker of [
  "async fn public_list_respects_explicit_tenant_fallback_locale()",
  'locale: "ru".to_string()',
  'locale: Some("FR".to_string())',
  'Some("RU")',
  'assert_eq!(items[0].title.as_deref(), Some("Только русский"))',
  'assert_eq!(items[0].slug.as_deref(), Some("tolko-russkiy"))'
]) {
  need(regression, marker, "focused SQLite regression");
}

for (const guard of [cacheGuard, serverFnGuard, channelGuard]) {
  need(
    guard,
    "list_public_visible_with_locale_fallback(",
    "retained native ordering guard",
  );
}

for (const marker of [
  "Native and unauthenticated GraphQL public detail and list reads use the same",
  "Channel-owned public delivery language selection",
  "Delete tombstones and historical backfill remain open"
]) {
  need(localPlan, marker, "Pages local plan");
}

forbid(owner, "Iggy", "Pages owner read path");
forbid(nativeAdapter, "Iggy", "native Pages storefront");
forbid(graphqlPublicList, "Iggy", "GraphQL public list");

if (failures.length > 0) {
  console.error("[verify-pages-public-list-locale-fallback] FAIL");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log(
  "[verify-pages-public-list-locale-fallback] PASS source_ready=true exact_channel_scope=true",
);
