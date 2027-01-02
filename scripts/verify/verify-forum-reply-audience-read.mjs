import fs from 'node:fs';
import path from 'node:path';

const root = process.cwd();
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const requireText = (source, needle, label) => {
  if (!source.includes(needle)) {
    throw new Error(`missing ${label}: ${needle}`);
  }
};

const topicVisibility = read(
  'crates/modules/rustok-forum/src/services/topic_audience_visibility.rs',
);
const replyOwner = read(
  'crates/modules/rustok-forum/src/services/reply_audience_read.rs',
);
const transport = read('crates/modules/rustok-forum/src/reply_read_transport.rs');
const rest = read('crates/modules/rustok-forum/src/controllers/replies.rs');
const additiveGraphql = read(
  'crates/modules/rustok-forum/src/graphql/reply_audience_query.rs',
);
const canonicalGraphql = read(
  'crates/modules/rustok-forum/src/graphql/query_runtime.rs',
);
const graphqlRuntime = read('crates/modules/rustok-forum/src/graphql/runtime_data.rs');
const nativeAdapter = read(
  'crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs',
);
const selector = read('crates/modules/rustok-forum/storefront/src/transport/mod.rs');
const contract = JSON.parse(
  read('crates/modules/rustok-forum/contracts/forum-reply-audience-read.json'),
);
const completion = JSON.parse(
  read('crates/modules/rustok-forum/contracts/forum-reply-legacy-cutover.json'),
);

requireText(
  topicVisibility,
  'pub async fn is_topic_owner_visible',
  'owner topic audience visibility',
);
requireText(
  topicVisibility,
  '.is_topic_category_visible_to_viewer(',
  'owner category floor',
);
requireText(
  replyOwner,
  'pub struct ForumReplyAudienceReadService',
  'reply read owner',
);
requireText(
  replyOwner,
  '.admit_exact_read(',
  'reply parent-topic authorization',
);
requireText(
  replyOwner,
  '.exact_read_still_current(',
  'reply parent-topic recheck after hydration',
);
requireText(
  transport,
  'ForumReplyReadOperation',
  'reply read operation identity',
);
requireText(
  transport,
  'FORUM_REPLY_READ_FACTS_DEADLINE',
  'reply facts deadline',
);
requireText(
  rest,
  '.list_authenticated_owner_visible_with_audience_context(',
  'REST exact reply list',
);
requireText(
  rest,
  '.get_authenticated_owner_visible_with_audience_context(',
  'REST exact selected reply',
);
requireText(
  additiveGraphql,
  'async fn forum_audience_replies',
  'authenticated additive exact GraphQL field',
);
requireText(
  additiveGraphql,
  'async fn forum_storefront_audience_replies',
  'storefront additive exact GraphQL field',
);
requireText(
  canonicalGraphql,
  'list_response_authenticated_owner_visible_with_audience_context',
  'canonical authenticated exact GraphQL field',
);
requireText(
  canonicalGraphql,
  'list_authenticated_storefront_visible_with_audience_context',
  'canonical authenticated storefront exact field',
);
requireText(
  graphqlRuntime,
  'reply_audience_read_service',
  'GraphQL runtime exact owner factory',
);
requireText(
  nativeAdapter,
  'list_authenticated_storefront_visible_with_audience_context',
  'native authenticated exact reply owner',
);
requireText(
  nativeAdapter,
  'list_public_storefront_visible_with_locale_fallback',
  'native public exact reply owner',
);
if (selector.includes('reply_audience_adapter')) {
  throw new Error('canonical selector must not retain duplicate reply adapters');
}

if (contract.task !== 'FORUM-20BF') throw new Error('unexpected task');
for (const key of [
  'owner_topic_visibility_enforces_category_and_richer_layers',
  'selected_reply_resolves_parent_topic_before_content',
  'reply_list_resolves_parent_topic_before_pagination',
  'rest_get_reply_uses_exact_owner',
  'rest_list_replies_uses_exact_owner',
  'graphql_authenticated_exact_field_added',
  'graphql_storefront_exact_field_added',
  'native_storefront_final_replies_use_exact_owner',
  'graphql_storefront_final_replies_use_exact_owner',
  'legacy_graphql_forum_replies_replaced',
  'legacy_graphql_storefront_replies_replaced',
  'legacy_base_storefront_reply_fetch_removed',
]) {
  if (!contract.read_boundary[key]) {
    throw new Error(`contract must lock ${key}`);
  }
}
if (!contract.compatibility.single_storefront_reply_fetch_per_transport) {
  throw new Error('contract must lock single storefront reply fetches');
}
if (!contract.compatibility.temporary_reply_adapters_removed) {
  throw new Error('contract must lock temporary adapter removal');
}
if (
  contract.downstream_completion !==
  'crates/modules/rustok-forum/contracts/forum-reply-legacy-cutover.json'
) {
  throw new Error('FORUM-20BF handoff must point to FORUM-20BG completion');
}
if (completion.task !== 'FORUM-20BG') {
  throw new Error('unexpected completion task');
}
if (contract.downstream_task !== 'FORUM-20BG') {
  throw new Error('unexpected downstream task');
}

// Storefront paths must admit the host Channel proof and pass it to the
// exact reply owner; the independent authoring entry points do not do so.
const functionBody = (source, name) => {
  const start = source.indexOf(`async fn ${name}(`);
  if (start < 0) throw new Error(`missing ${name}`);
  const end = source.indexOf('async fn ', start + 9);
  return source.slice(start, end < 0 ? source.length : end);
};
const nativePages = read(
  'crates/modules/rustok-forum/storefront/src/transport/native_server_adapter_pages.rs',
);
for (const [source, name] of [
  [canonicalGraphql, 'forum_storefront_replies'],
  [additiveGraphql, 'forum_storefront_audience_replies'],
  [additiveGraphql, 'load_visible_storefront_reply'],
  [nativeAdapter, 'storefront_forum_native'],
  [nativeAdapter, 'storefront_reply_current_revision_native'],
  [nativeAdapter, 'storefront_reply_quote_revision_native'],
  [nativePages, 'storefront_forum_reply_page_native'],
]) {
  const body = functionBody(source, name);
  requireText(body, 'ForumPublicationLocale::admit(', `${name} Channel proof`);
  const ownerStart = body.indexOf('let reply_audience_service =');
  const owner = ownerStart < 0 ? body : body.slice(ownerStart, body.indexOf(';', ownerStart));
  requireText(owner, '.with_publication_locales(publication.policy())', `${name} selected reply owner`);
  if (body.includes('tenant.default_locale')) {
    throw new Error(`${name} must not reconstruct Tenant language`);
  }
}
const bodyOwner = read('crates/modules/rustok-forum/src/services/reply.rs');
const fetch = functionBody(bodyOwner, 'fetch_reply_page');
for (const marker of [
  'policy.exact_candidates(locale)',
  'forum_reply::Column::Id.in_subquery(translated)',
  'channel.channel_id',
  'channel.revision',
  'policy.enabled_locales()',
  'ReplyCursor::decode_scoped(raw, scope.as_deref())',
]) requireText(fetch, marker, 'reply selection before keyset paging');
if (fetch.indexOf('in_subquery(translated)') > fetch.indexOf('.limit(per_page + 1)')) {
  throw new Error('reply language must be selected before lookahead');
}
const cursorOwner = read('crates/modules/rustok-forum/src/dto/reply.rs');
requireText(cursorOwner, 'if scope != expected', 'exact scoped cursor comparison');
requireText(cursorOwner, 'Forum reply list cursor scope mismatch', 'typed cursor rejection');
requireText(bodyOwner, '.select_exact(locale, &bodies,', 'exact saved body selection');
requireText(bodyOwner, 'quote_revision_ids.get(&(reply.id, body.locale.clone()))', 'selected relation revision');
for (const key of [
  'request_bound_channel_policy_before_storefront_read',
  'exact_saved_body_and_relation_revision_share_snapshot',
  'filter_exact_candidates_before_keyset_and_lookahead',
  'cursor_bound_to_channel_revision_and_language_inventory',
  'independent_owner_read_preserves_saved_languages',
]) {
  if (!contract.selected_publication?.[key]) throw new Error(`contract must lock ${key}`);
}

console.log('forum reply audience read composition verified');
