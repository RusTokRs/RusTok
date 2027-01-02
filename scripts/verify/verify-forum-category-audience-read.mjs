import fs from 'node:fs';
import path from 'node:path';

const root = process.cwd();
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const exists = (relative) => fs.existsSync(path.join(root, relative));
const requireText = (source, needle, label) => {
  if (!source.includes(needle)) {
    throw new Error(`missing ${label}: ${needle}`);
  }
};

const snapshotPath = 'crates/modules/rustok-forum/src/graphql/query.rs';
const cleanupPath =
  'crates/modules/rustok-forum/contracts/forum-graphql-query-snapshot-cleanup.json';
const transport = read('crates/modules/rustok-forum/src/category_read_transport.rs');
const visibility = read(
  'crates/modules/rustok-forum/src/services/category_audience_visibility.rs',
);
const owner = read(
  'crates/modules/rustok-forum/src/services/category_audience_read.rs',
);
const ownerInline = owner;
const services = read('crates/modules/rustok-forum/src/services/mod.rs');
const lib = read('crates/modules/rustok-forum/src/lib.rs');
const rest = read('crates/modules/rustok-forum/src/controllers/categories.rs');
const restTree = read('crates/modules/rustok-forum/src/controllers/category_tree.rs');
const graphql = read('crates/modules/rustok-forum/src/graphql/query_runtime.rs');
const graphqlTree = read(
  'crates/modules/rustok-forum/src/graphql/category_tree_query.rs',
);
const graphqlRuntime = read('crates/modules/rustok-forum/src/graphql/runtime_data.rs');
const graphqlModule = read('crates/modules/rustok-forum/src/graphql/mod.rs');
const graphqlAdapter = read(
  'crates/modules/rustok-forum/storefront/src/transport/graphql_adapter.rs',
);
const nativeAdapter = read(
  'crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs',
);
const contract = JSON.parse(
  read('crates/modules/rustok-forum/contracts/forum-category-audience-read.json'),
);
const cleanup = JSON.parse(read(cleanupPath));

requireText(
  transport,
  'ForumCategoryReadOperation',
  'category read operation identity',
);
requireText(
  transport,
  'FORUM_CATEGORY_READ_FACTS_DEADLINE',
  'category facts deadline',
);
requireText(
  visibility,
  'ForumCategoryAudienceVisibilityService',
  'category audience visibility owner',
);
requireText(
  visibility,
  '.is_category_visible_to_viewer(',
  'base category visibility floor',
);
requireText(
  visibility,
  'policy.effective_layers',
  'inherited richer category layers',
);
requireText(
  owner,
  'pub struct ForumCategoryAudienceReadService',
  'category read owner',
);
requireText(
  owner,
  'list_authenticated_owner_visible_with_audience_context',
  'authenticated exact category list',
);
requireText(
  owner,
  'list_public_storefront_visible_with_locale_fallback',
  'public exact category list',
);
requireText(
  owner,
  'tree_authenticated_owner_visible_with_audience_context',
  'exact category tree',
);
const categoryRead = read('crates/modules/rustok-forum/src/services/category_taxonomy_read.rs');
const treeRead = read('crates/modules/rustok-forum/src/services/category_taxonomy_tree_read.rs');
const taxonomy = read('crates/modules/rustok-taxonomy/src/owner_category_read.rs');
for (const marker of ['load_scoped_categories_for_publication(', '.select_exact(', 'load_visible_category_projections(', 'admitted_parents', 'projected.retain(|id, _| !unavailable.contains(id))']) {
  requireText(categoryRead, marker, 'selected Category owner');
}
for (const marker of ['load_category_projections(', '.load_category_parents(', 'validate_category_parent_projection(', 'if !canonical.contains_key(&id)', 'categories.retain(']) {
  requireText(treeRead, marker, 'complete hierarchy before language pruning');
}
requireText(taxonomy, 'load_scoped_categories_for_publication_in', 'strict Taxonomy selected publication');
requireText(taxonomy, 'Taxonomy Category publication identity coverage is incomplete', 'strict coverage before language exclusion');
requireText(owner, 'self.validate_publication(storage, &locale, Some(&context))?', 'selected authenticated Category proof');
const listOwner = owner.slice(owner.indexOf('async fn list_visible('), owner.indexOf('pub async fn tree_authenticated_owner_visible_with_audience_context('));
if (listOwner.includes('if candidates.is_empty()')) throw new Error('selected list must scan past an empty language-filtered raw batch');
const seo = read('crates/modules/rustok-forum/src/seo_audience_targets.rs');
requireText(seo, 'public_discovery(runtime).with_publication_locales(publication)', 'SEO shared selected owner');

for (const source of [graphql, nativeAdapter]) {
  requireText(source, 'ForumPublicationLocale::admit(', 'shared storefront publication admission');
  requireText(source, '.with_publication_locales(publication.policy())', 'shared selected Category projection');
}
requireText(
  owner,
  'visible_total',
  'single allowed pagination sequence',
);
requireText(
  owner,
  'prune_category_nodes',
  'tree pruning before output',
);
requireText(
  owner,
  'category_tree_stats',
  'tree metadata recomputation',
);
requireText(
  ownerInline,
  'get_authenticated_storefront_list_visible_with_audience_context',
  'storefront selected-category list-scope owner',
);
requireText(
  services,
  'mod category_audience_read;',
  'canonical category read module composition',
);
requireText(
  services,
  'ForumCategoryAudienceReadService',
  'services export',
);
requireText(
  lib,
  'category_read_audience_port_context',
  'public category transport export',
);
requireText(
  rest,
  '.list_authenticated_owner_visible_with_audience_context(',
  'REST category list exact owner',
);
requireText(
  rest,
  '.get_authenticated_owner_visible_with_audience_context(',
  'REST selected category exact owner',
);
requireText(
  restTree,
  '.tree_authenticated_owner_visible_with_audience_context(',
  'REST category tree exact owner',
);
for (const field of [
  'async fn forum_categories(',
  'async fn forum_category(',
  'async fn forum_storefront_categories(',
]) {
  requireText(graphql, field, `canonical GraphQL field ${field}`);
}
requireText(
  graphql,
  'category_read_audience_port_context(',
  'trusted GraphQL category context',
);
requireText(
  graphql,
  'exact_category_audience_owner',
  'GraphQL exact category metrics',
);
requireText(
  graphqlTree,
  '.tree_authenticated_owner_visible_with_audience_context(',
  'GraphQL category tree exact owner',
);
requireText(
  graphqlRuntime,
  'category_audience_read_service',
  'GraphQL runtime category owner factory',
);
requireText(
  graphqlModule,
  '#[path = "query_runtime.rs"]',
  'canonical GraphQL query selector',
);
requireText(
  graphqlAdapter,
  'forumStorefrontCategoryTree',
  'canonical GraphQL storefront category request',
);
requireText(
  nativeAdapter,
  'ForumCategoryAudienceReadService',
  'native exact category owner',
);
requireText(
  nativeAdapter,
  'category_read_audience_port_context(',
  'native trusted category context',
);
requireText(
  nativeAdapter,
  'load_audience_visible_category(',
  'native selected-category exact gate',
);
requireText(
  nativeAdapter,
  'get_authenticated_storefront_list_visible_with_audience_context',
  'native selected-category list-scope owner call',
);
if (exists(snapshotPath)) {
  throw new Error('legacy GraphQL query snapshot must be removed');
}

if (contract.task !== 'FORUM-20BH') throw new Error('unexpected task');
for (const key of [
  'base_public_authenticated_floor_preserved',
  'inherited_richer_category_layers_enforced',
  'list_filters_before_output_pagination',
  'list_items_and_total_share_exact_allowed_sequence',
  'tree_prunes_denied_nodes_before_output',
  'tree_total_and_max_depth_recomputed_after_pruning',
  'selected_channel_language_before_category_copy',
  'strict_taxonomy_identity_and_hierarchy_before_language_filter',
  'selected_tree_list_detail_prune_untranslated_ancestors',
  'category_list_scans_past_empty_raw_language_batch',
  'seo_uses_same_selected_public_discovery_owner',
  'rest_category_list_uses_exact_owner',
  'rest_selected_category_uses_exact_owner',
  'rest_category_tree_uses_exact_owner',
  'graphql_forum_categories_uses_exact_owner',
  'graphql_forum_category_uses_exact_owner',
  'graphql_storefront_categories_uses_exact_owner',
  'graphql_category_tree_uses_exact_owner',
  'native_storefront_categories_use_exact_owner',
  'native_requested_category_uses_exact_single_owner',
  'native_requested_category_is_not_limited_to_first_page',
]) {
  if (!contract.read_boundary[key]) {
    throw new Error(`contract must lock ${key}`);
  }
}
if (!contract.compatibility.canonical_graphql_runtime_uses_query_runtime) {
  throw new Error('contract must lock the canonical GraphQL runtime selector');
}
if (!contract.compatibility.legacy_query_snapshot_removed) {
  throw new Error('contract must lock legacy query snapshot removal');
}
if (contract.graphql_snapshot_cleanup_contract !== cleanupPath) {
  throw new Error('category handoff must point to snapshot cleanup completion');
}
if (cleanup.task !== 'FORUM-20BN') {
  throw new Error('unexpected snapshot cleanup task');
}
if (contract.downstream_task !== 'FORUM-20BI') {
  throw new Error('unexpected downstream task');
}

console.log('forum category audience read composition verified');
