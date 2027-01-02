import fs from 'node:fs';
import path from 'node:path';

const root = process.cwd();
const forum = 'crates/modules/rustok-forum';
const read = (file) => fs.readFileSync(path.join(root, forum, file), 'utf8');
const requireText = (text, marker, label) => {
  if (!text.includes(marker)) throw new Error(`missing ${label}: ${marker}`);
};
const withoutTests = (text) => text.split('#[cfg(test)]')[0];
const functionBody = (text, name) => {
  const start = text.indexOf(`async fn ${name}(`);
  if (start < 0) throw new Error(`missing ${name}`);
  const end = text.indexOf('async fn ', start + 9);
  return text.slice(start, end < 0 ? text.length : end);
};

// Authenticated independent owner APIs do not become storefront reads just
// because the host happens to resolve a Channel. Their fallback is neutral.
for (const file of [
  'categories', 'category_tree', 'topics', 'replies', 'read_state',
  'content_commands', 'quote_commands', 'moderation', 'topic_redirect',
]) {
  // Replies contains a small test module before its selected read handler.
  const text = read(`src/controllers/${file}.rs`);
  const owner = file === 'topic_redirect' ? withoutTests(text) : text;
  if (/\b(?:tenant|binding)\.default_locale\b/.test(owner)) {
    throw new Error(`${file}: independent owner may not use Tenant language`);
  }
}
for (const file of [
  'query_runtime', 'category_tree_query', 'reply_audience_query', 'read_state',
  'content_commands', 'quote_commands', 'mutation', 'storefront_read_state',
]) {
  if (read(`src/graphql/${file}.rs`).includes('let (storage, default_locale)')) {
    throw new Error(`${file}: owner context cannot extract Tenant language`);
  }
}

const quoteOwner = functionBody(read('src/services/quote_content_read.rs'), 'resolve_visible');
requireText(quoteOwner, 'policy.matches_publication(tenant_id, slug, &locale)', 'exact quote publication locale');
requireText(quoteOwner, '!owner_read', 'independent owner quote exemption');
if (quoteOwner.indexOf('policy.matches_publication') > quoteOwner.indexOf('begin_with_config')) {
  throw new Error('historical quote policy must precede persisted reads');
}
for (const [file, entry] of [
  ['src/controllers/quote_content.rs', 'get_public_quote_content'],
  ['src/graphql/quote_query.rs', 'forum_quote_content'],
  ['storefront/src/transport/native_server_adapter.rs', 'resolve_quote_content_native'],
]) {
  const text = functionBody(read(file), entry);
  requireText(text, 'ForumPublicationLocale::admit(', `${entry} Channel proof`);
  requireText(text, '.with_publication_locales(', `${entry} selected historical quote owner`);
  requireText(text, 'Some(&locale)', `${entry} exact assertion locale`);
}
for (const [file, entry] of [
  ['src/controllers/quote_content.rs', 'get_owner_quote_content'],
  ['src/graphql/quote_query.rs', 'forum_quote_content_owner'],
]) {
  const text = functionBody(read(file), entry);
  if (text.includes('ForumPublicationLocale::admit(')) {
    throw new Error(`${entry}: independent owner may inspect saved disabled language`);
  }
}
const memberQuery = functionBody(read('src/graphql/member_card_query.rs'), 'forum_member_cards');
requireText(memberQuery, 'ForumPublicationLocale::admit(', 'member card Channel proof');
requireText(memberQuery, 'validate_forum_read_context(', 'member card admitted identity');
requireText(memberQuery, '.read_for_audience(storage, audience, &requested_user_ids, &publication)', 'member card selected owner input');
const memberOwner = functionBody(read('src/services/member_card.rs'), 'read_for_audience');
for (const marker of ['storage: StorageScope', 'Some(publication.requested())', 'Some(publication.default_locale())', 'validate_audience(audience)']) {
  requireText(memberOwner, marker, 'member card selected Profiles scope');
}
const topicPage = functionBody(read('storefront/src/transport/native_server_adapter_pages.rs'), 'storefront_forum_topic_page_native');
requireText(topicPage, 'ForumPublicationLocale::admit(', 'native topic continuation proof');
if (topicPage.split('.with_list_publication(publication.policy())').length !== 3) {
  throw new Error('native topic continuation must bind both selected owners');
}
console.log('Forum independent owner and historical quote publication locales verified');
