import fs from 'node:fs';
import path from 'node:path';

const root = process.cwd();
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const requireText = (source, needle, label) => {
  if (!source.includes(needle)) {
    throw new Error(`missing ${label}: ${needle}`);
  }
};

const graphqlQuery = read(
  'crates/modules/rustok-forum/src/graphql/storefront_audience_topics.rs',
);
const graphqlAdapter = read(
  'crates/modules/rustok-forum/storefront/src/transport/graphql_adapter.rs',
);
const nativeAdapter = read(
  'crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs',
);
const selector = read('crates/modules/rustok-forum/storefront/src/transport/mod.rs');
const contract = JSON.parse(
  read(
    'crates/modules/rustok-forum/contracts/forum-topic-audience-storefront-list-composition.json',
  ),
);
const replyContract = JSON.parse(
  read('crates/modules/rustok-forum/contracts/forum-reply-audience-read.json'),
);

const ownerList = read('crates/modules/rustok-forum/src/services/topic.rs');
const readState = read('crates/modules/rustok-forum/src/graphql/storefront_read_state.rs');
const taxonomy = read('crates/modules/rustok-taxonomy/ports/src/lib.rs');
const taxonomyAdapter = read('crates/modules/rustok-distribution/src/forum_taxonomy_port.rs');
const nativeData = nativeAdapter.slice(nativeAdapter.indexOf('async fn storefront_forum_native('), nativeAdapter.indexOf('async fn storefront_topic_read_state_native(') > 0 ? nativeAdapter.indexOf('async fn storefront_topic_read_state_native(') : nativeAdapter.length);
for (const [label, body] of [['public GraphQL', graphqlQuery], ['personalized GraphQL', readState], ['native', nativeData]]) {
  for (const marker of ['ForumPublicationLocale::admit(', '.with_list_publication(publication.policy())']) {
    requireText(body, marker, label + ' selected Channel list');
  }
}
for (const marker of ['policy.matches_publication(storage.for_adapter()', 'forum_topic_translation::Column::Locale.is_in(policy.exact_candidates(locale))', 'channel.channel_id', 'channel.revision', 'publication.is_none() && filter.search.is_none()', 'policy.select_exact(locale', 'resolve_term_names_for_publication(', 'available_locales.retain(|tag| policy.admits(tag))']) {
  requireText(ownerList, marker, 'selected owner list');
}
const nativePages = read('crates/modules/rustok-forum/storefront/src/transport/native_server_adapter_pages.rs');
const continuation = nativePages.slice(nativePages.indexOf('async fn storefront_forum_topic_page_native('), nativePages.indexOf('async fn storefront_forum_topic_page_authenticated_native('));
requireText(continuation, 'ForumPublicationLocale::admit(', 'native continuation exact request proof');
if (continuation.split('.with_list_publication(publication.policy())').length !== 3) {
  throw new Error('both native topic continuation variants must use selected owner');
}
if (continuation.includes('tenant.default_locale')) throw new Error('native topic continuation cannot use Tenant language');
requireText(taxonomy, 'resolve_exact_name_for_locale_chain', 'shared Taxonomy exact name contract');
requireText(taxonomyAdapter, 'TaxonomyOwnerReader::load_term_names_in(', 'selected Taxonomy owner projection');
requireText(taxonomyAdapter, 'resolve_exact_name_for_locale_chain(&candidates)', 'selected Taxonomy exact names');
const flags = ['selected_channel_language_before_keyset_and_lookahead', 'selected_exact_saved_translation_before_search_and_metadata', 'cursor_bound_to_channel_identity_and_language_policy_revision', 'selected_tag_names_no_unrelated_fallback', 'independent_owner_inventory_unchanged'];
for (const flag of flags) if (contract.composition_boundary[flag] !== true) throw new Error('missing selected list contract: ' + flag);

requireText(
  graphqlQuery,
  '.topic_audience_list_service(db.clone(), event_bus.clone())',
  'public GraphQL exact pagination owner',
);
requireText(
  graphqlQuery,
  'list_public_storefront_visible_with_locale_fallback',
  'public GraphQL exact list call',
);
requireText(
  graphqlQuery,
  'rustok_api::StorageScope::graphql(ctx, None)?',
  'public GraphQL tenant validation',
);
requireText(
  graphqlAdapter,
  'forumStorefrontAudienceTopics',
  'GraphQL exact public fallback field',
);
requireText(
  graphqlAdapter,
  'forumStorefrontUnreadTopics',
  'GraphQL authenticated unread path',
);
requireText(
  graphqlAdapter,
  'markForumStorefrontTopicRead',
  'GraphQL exact mark-read preservation',
);
requireText(
  nativeAdapter,
  'ForumTopicReadOperation::TopicList',
  'native exact topic-list context',
);
requireText(
  nativeAdapter,
  'list_topics_with_unread_audience_visible',
  'native authenticated exact unread owner',
);
requireText(
  nativeAdapter,
  'list_public_storefront_visible_with_locale_fallback',
  'native public exact list owner',
);
requireText(
  nativeAdapter,
  'mark_topic_read_current_audience_visible',
  'native exact mark-read preservation',
);
requireText(
  selector,
  'native_server_adapter::fetch_storefront_forum_server',
  'canonical native storefront selector',
);
requireText(
  selector,
  'graphql_adapter::fetch_storefront_forum_graphql',
  'canonical GraphQL storefront selector',
);

if (contract.task !== 'FORUM-20BE') throw new Error('unexpected task');
for (const key of [
  'native_authenticated_list_uses_exact_unread_owner',
  'native_public_list_uses_exact_public_owner',
  'graphql_public_exact_field_added',
  'graphql_adapter_public_fallback_uses_exact_field',
  'selected_topic_exact_owner_preserved',
  'mark_read_exact_owner_preserved',
]) {
  if (!contract.composition_boundary[key]) {
    throw new Error(`contract must lock ${key}`);
  }
}
if (!contract.compatibility.canonical_transport_adapters_updated) {
  throw new Error('contract must lock canonical adapter updates');
}
if (contract.compatibility.parallel_transport_adapters_added) {
  throw new Error('FORUM-20BE must not retain parallel topic-list adapters');
}
if (!contract.composition_boundary.reply_owner_read_changed) {
  throw new Error('FORUM-20BE handoff must record delivered reply-owner migration');
}
if (contract.downstream_completion !== 'crates/modules/rustok-forum/contracts/forum-reply-audience-read.json') {
  throw new Error('FORUM-20BE handoff must point to the reply-read contract');
}
if (replyContract.task !== 'FORUM-20BF') {
  throw new Error('unexpected reply-read completion task');
}
if (contract.downstream_task !== 'FORUM-20BF') {
  throw new Error('unexpected downstream task');
}

console.log('forum topic audience storefront list composition verified');
