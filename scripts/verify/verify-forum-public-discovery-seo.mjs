import fs from 'node:fs';
import path from 'node:path';
import { containsMarker } from './lib/forum-source-verification.mjs';

const root = path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT || '.');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const requireText = (source, needle, label) => {
  if (!containsMarker(source, needle)) {
    throw new Error(`missing ${label}: ${needle}`);
  }
};
const rejectText = (source, needle, label) => {
  if (source.includes(needle)) {
    throw new Error(`forbidden ${label}: ${needle}`);
  }
};

const owner = read('crates/modules/rustok-forum/src/services/public_discovery.rs');
const services = read('crates/modules/rustok-forum/src/services/mod.rs');
const lib = read('crates/modules/rustok-forum/src/lib.rs');
const module = read('crates/modules/rustok-forum/src/module.rs');
const seo = read('crates/modules/rustok-forum/src/seo_audience_targets.rs');
const legacySeo = read('crates/modules/rustok-forum/src/seo_targets.rs');
const searchProjection = read('crates/modules/rustok-forum/src/search_projection.rs');
const searchEngine = read('crates/modules/rustok-search/src/engine.rs');
const searchIngestion = read('crates/modules/rustok-search/src/ingestion.rs');
const storefrontCore = read('crates/modules/rustok-forum/storefront/src/core.rs');
const contract = JSON.parse(
  read('crates/modules/rustok-forum/contracts/forum-public-discovery-seo.json'),
);
const routeCutover = JSON.parse(
  read('crates/modules/rustok-forum/contracts/forum-search-canonical-route-cutover.json'),
);
const upstream = JSON.parse(
  read('crates/modules/rustok-forum/contracts/forum-category-audience-read.json'),
);

for (const marker of [
  'pub struct ForumPublicDiscoveryService',
  'ForumCategoryAudienceReadService',
  'ForumTopicAudienceReadService',
  'get_public_category_with_locale_fallback',
  'get_public_topic_with_locale_fallback',
  'get_public_storefront_visible_with_locale_fallback',
]) {
  requireText(owner, marker, 'exact public discovery owner');
}
requireText(services, 'mod public_discovery;', 'public discovery module');
requireText(
  services,
  'pub use public_discovery::ForumPublicDiscoveryService;',
  'public discovery service export',
);
requireText(lib, 'ForumPublicDiscoveryService', 'crate public discovery export');
requireText(lib, 'mod seo_audience_targets;', 'exact SEO wrapper module');
requireText(lib, 'mod seo_targets;', 'legacy SEO mapper module preservation');
requireText(module, 'fn register_runtime_extensions(', 'module runtime registration');
requireText(
  module,
  /register_seo_target_provider\(\s*extensions,\s*seo_audience_targets::ForumCategorySeoTargetProvider,?\s*\)/,
  'exact category SEO registration',
);
requireText(
  module,
  /register_seo_target_provider\(\s*extensions,\s*seo_audience_targets::ForumTopicSeoTargetProvider,?\s*\)/,
  'exact topic SEO registration',
);

for (const marker of [
  'SeoTargetLoadScope::Authoring',
  'get_public_category_with_locale_fallback',
  'get_public_topic_with_locale_fallback',
  'async fn resolve_route(',
  'async fn list_bulk_summaries_page(',
  'async fn sitemap_candidates(',
  'category_provider().load_target',
  'topic_provider().load_target',
  'crate::seo_targets::seo_category_route_service(runtime)',
  'ForumTopicRouteService',
  'parse_canonical_forum_route',
]) {
  requireText(seo, marker, 'exact SEO wrapper');
}
// Each actual registered provider must gate publication before discovery,
// select exact candidates before mapping metadata, and reject disabled URI locales.
for (const kind of ['Category', 'Topic']) {
  const start = seo.indexOf(`impl SeoTargetProvider for Forum${kind}SeoTargetProvider`);
  const route = seo.indexOf('async fn resolve_route(', start);
  const end = seo.indexOf('async fn list_bulk_summaries_page(', route);
  const load = seo.slice(start, route);
  const resolve = seo.slice(route, end);
  for (const marker of ['runtime.route_publication(', 'SeoRoutePublication::Unavailable => return Ok(None)', '.with_publication_locales(publication)']) {
    requireText(load, marker, `Forum ${kind} selected publication`);
  }
  const gate = load.indexOf('runtime.route_publication(');
  const discovery = load.indexOf('let discovery = public_discovery(runtime)');
  const map = load.indexOf(`map_${kind.toLowerCase()}_response(item)`);
  if (!(gate >= 0 && discovery > gate && map > load.indexOf('.with_publication_locales(publication)'))) {
    throw new Error(`Forum ${kind} selected publication must precede metadata mapping`);
  }
  for (const marker of ['runtime.route_publication(', 'policy.admits(&locale)', '.exact_candidates(&locale)', 'parse_forum_route(request.route)']) {
    requireText(resolve, marker, `Forum ${kind} scoped route`);
  }
  rejectText(resolve, `${kind.toLowerCase()}_provider().resolve_route`, 'alternate public route executor');
}
const categoryOwner = read('crates/modules/rustok-forum/src/services/category_taxonomy_read.rs');
const topicOwner = read('crates/modules/rustok-forum/src/services/topic_audience_read.rs');
requireText(categoryOwner, 'load_scoped_categories_for_publication(', 'selected Category owner projection');
requireText(categoryOwner, 'policy.select_exact(', 'selected Category locale validation');
requireText(topicOwner, 'policy.select_exact(', 'selected Topic owner locale validation');
requireText(owner, 'with_publication_locales(', 'shared public discovery owner projection');
const localeTests = read('crates/modules/rustok-forum/tests/seo_audience_targets_sqlite.rs');
for (const marker of ['missing selected policy', 'foreign selected channel', 'foreign storage policy', 'disabled route locale must not resolve', 'independent authoring keeps saved translation', 'selected language is not an audience grant', 'restored.canonical_route, old_route']) {
  requireText(localeTests, marker, 'Forum Channel locale SQLite evidence');
}

for (const forbidden of ['CategoryService', 'TopicService', 'SecurityContext::system()']) {
  rejectText(seo, forbidden, 'SEO wrapper policy duplication');
}
requireText(legacySeo, 'crate::ForumCategoryRouteService::new(runtime.db.clone()).with_port(seo_taxonomy_port(runtime))', 'SEO category route capability composition');
requireText(legacySeo, 'runtime.runtime_extensions.get::<std::sync::Arc<dyn crate::ForumTaxonomyPort>>()', 'SEO host taxonomy capability');

for (const marker of [
  'pub struct ForumCategorySeoTargetProvider',
  'pub struct ForumTopicSeoTargetProvider',
  'map_category_response',
  'map_topic_response',
  'parse_forum_route',
]) {
  requireText(legacySeo, marker, 'legacy SEO mapping preservation');
}

for (const marker of [
  'ForumCategoryRouteService',
  'ForumTopicRouteService',
  'exact_category_route',
  'exact_topic_route',
  '.canonical_descriptor(',
  'category.effective_locale != locale',
  'topic.effective_locale != locale',
  'format!("{topic_route}?reply={reply_id}")',
  '"route": route',
]) {
  requireText(searchProjection, marker, 'Forum Search canonical route projection');
}
for (const forbidden of [
  '"/modules/forum?category=',
  '"/modules/forum?topic=',
]) {
  rejectText(searchProjection, forbidden, 'retired Forum Search UUID projection');
}

for (const marker of [
  'const FORUM_SOURCE_MODULE: &str = "forum"',
  'const FORUM_CATEGORY_ENTITY_TYPE: &str = "forum_category"',
  'const FORUM_TOPIC_ENTITY_TYPE: &str = "forum_topic"',
  'canonical_forum_projected_result_url(value)',
  'value.payload.get("route")',
  'canonical_forum_category_route',
  'canonical_forum_topic_route',
  'rustok_api::normalize_locale_tag',
  'forum_topic_short_identity',
  'canonical_url_accepts_owner_projected_forum_category_topic_and_reply_routes',
  'canonical_url_rejects_stale_or_malformed_forum_route_projections',
]) {
  requireText(searchEngine, marker, 'canonical Forum Search result routes');
}
for (const forbidden of [
  'const FORUM_STOREFRONT_ROUTE',
  'canonical_forum_reply_result_url',
  '{FORUM_STOREFRONT_ROUTE}?category=',
  '{FORUM_STOREFRONT_ROUTE}?topic=',
]) {
  rejectText(searchEngine, forbidden, 'retired Search-owned Forum URL construction');
}

for (const marker of [
  'Some(format!("/{locale}/forum/c/{slug}"))',
  'Some(format!("/{locale}/forum/t/{short_id}/{slug}"))',
  'category_href(item.effective_locale.as_str(), item.slug.as_str())',
  'topic_href(',
]) {
  requireText(storefrontCore, marker, 'Forum canonical storefront route');
}
rejectText(storefrontCore, '?category={category_id}', 'retired category UUID card route');
rejectText(storefrontCore, '?topic={topic_id}', 'retired topic UUID card route');
// Note: DomainEvent::ForumTopicCreated is delivered in Search projection by FORUM-20BJ.

if (contract.task !== 'FORUM-20BI') throw new Error('unexpected task');
for (const key of [
  'anonymous_public_only',
  'category_inherited_base_floor_enforced',
  'category_richer_layers_enforced',
  'topic_open_status_enforced',
  'topic_route_channel_enforced',
  'topic_inherited_category_layers_enforced',
  'topic_local_narrowing_enforced',
  'authentication_role_trust_group_and_explicit_user_targets_absent',
  'missing_foreign_and_denied_targets_are_indistinguishable',
]) {
  if (!contract.discovery_boundary[key]) {
    throw new Error(`contract must lock discovery boundary ${key}`);
  }
}
for (const key of [
  'authoring_scope_preserves_managed_legacy_load',
  'public_target_load_uses_exact_discovery',
  'public_route_resolution_uses_exact_discovery',
  'selected_channel_publication_required_for_scoped_routes',
  'exact_configured_locale_candidates_before_metadata',
  'disabled_route_and_alternates_excluded',
  'public_metadata_maps_admitted_owner_snapshot',
  'authoring_and_inventory_are_channel_independent',
  'bulk_summaries_filter_exact_public_targets',
  'sitemap_candidates_filter_exact_public_targets',
  'legacy_mapping_and_schema_payload_preserved',
]) {
  if (!contract.seo_boundary[key]) {
    throw new Error(`contract must lock SEO boundary ${key}`);
  }
}
for (const key of [
  'forum_category_result_route_added',
  'forum_topic_result_route_added',
  'canonical_source_entity_pair_required',
  'spoofed_source_entity_pairs_fail_closed',
  'forum_storefront_query_keys_reused',
]) {
  if (!contract.search_boundary[key]) {
    throw new Error(`historical FORUM-20BI contract must retain ${key}`);
  }
}
for (const key of [
  'forum_index_storage_changed',
]) {
  if (contract.search_boundary[key]) {
    throw new Error(`historical contract must keep undelivered boundary false: ${key}`);
  }
}
if (routeCutover.task !== 'FORUM-24Q') throw new Error('unexpected route cutover task');
if (!routeCutover.projection_owner?.category_exact_locale_required) {
  throw new Error('FORUM-24Q must require exact category locale projection');
}
if (!routeCutover.projection_owner?.topic_exact_locale_required) {
  throw new Error('FORUM-24Q must require exact topic locale projection');
}
if (!routeCutover.search_boundary?.owner_projected_route_required) {
  throw new Error('FORUM-24Q must require owner-projected Search routes');
}
if (!routeCutover.reindex?.legacy_documents_fail_closed_until_reindexed) {
  throw new Error('FORUM-24Q must fail closed for stale Search documents');
}
if (routeCutover.reindex?.compatibility_fallback_added) {
  throw new Error('FORUM-24Q must not add a compatibility fallback');
}
if (
  upstream.downstream_completion !==
  'crates/modules/rustok-forum/contracts/forum-public-discovery-seo.json'
) {
  throw new Error('category-read handoff must point to FORUM-20BI completion');
}
for (const key of ['search_index_changed', 'seo_changed', 'deep_link_changed']) {
  if (!upstream.read_boundary[key]) {
    throw new Error(`upstream contract must advance ${key}`);
  }
}
if (!upstream.compatibility.search_change_is_route_contract_only) {
  throw new Error('upstream contract must bound the original Search change');
}
if (upstream.compatibility.forum_search_projection_consumer_wired) {
  throw new Error('upstream contract must not claim Forum Search projection wiring');
}
if (contract.downstream_task !== 'FORUM-20BJ' && contract.downstream_task !== 'FORUM-20BK') {
  throw new Error('unexpected historical downstream task');
}

console.log('forum exact public discovery, SEO, and Search route composition verified');
