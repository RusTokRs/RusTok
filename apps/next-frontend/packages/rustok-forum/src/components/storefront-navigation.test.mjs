import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { revealScrollportItem, tocScrollDelta } from '../../../../src/shared/ui/table-of-contents-scroll.ts';
import { hasTopicFeedNarrowing } from './topic-feed-selection.ts';
import { forumBreadcrumbTrail, forumCategoryHref, forumCategoryContext, forumCategoryLink, forumDiscussionReturnHref, forumFeedHref, forumFeedReturnHref, forumFeedTabHref, forumNewTopicTarget, forumRelatedTopics, forumReplyHref, forumSearchHref, forumTagHref, forumTopicFeedHref, forumTopicHref, forumTopicShareHref, normalizeForumFeedTab, normalizeForumSearch, normalizeForumTagId } from './category-route.ts';
import { isForumReplyId, focusForumReplyPost } from './reply-anchor.ts';
import { forumThreadActiveAnchor, forumThreadOutline, forumThreadParentLink, forumThreadPostNumbers, threadReplyAnchor } from './thread-outline.ts';

test('category links use the owner route and reject non-canonical segments', () => {
  assert.equal(forumCategoryHref('en-US', 'platform-news'), '/en-US/forum/c/platform-news');
  for (const slug of ['..', 'a/b', 'a%2fb', 'a#b', 'alpha\n', 'alpha?', '']) {
    assert.equal(forumCategoryHref('en', slug), undefined, slug);
  }
  assert.equal(forumCategoryHref('//outside', 'platform-news'), undefined);
});

test('category context uses only visible ancestors and direct children', () => {
  const root = { id: 'root', parentId: 'unlisted' };
  const branch = { id: 'branch', parentId: 'root' };
  const leaf = { id: 'leaf', parentId: 'branch' };
  const unrelated = { id: 'unrelated' };
  const tree = [unrelated, leaf, root, branch];
  assert.deepEqual(forumCategoryContext(tree, 'branch'), {
    current: branch, ancestors: [root], children: [leaf],
  });
  assert.deepEqual(forumCategoryContext(tree, 'leaf').ancestors, [root, branch]);
  assert.deepEqual(forumCategoryContext(tree, 'unlisted').children, []);
  assert.deepEqual(forumCategoryContext([{ id: 'self', parentId: 'self' }], 'self').children, []);
});

test('new-topic placement requires a visible category and never selects the first category', () => {
  const first = '10101010-1010-1010-1010-101010101010';
  const selected = 'abcdefab-abcd-abcd-abcd-abcdefabcdef';
  const items = [{ id: first }, { id: selected }];
  assert.equal(forumNewTopicTarget([], null), null);
  assert.equal(forumNewTopicTarget([], selected), null);
  assert.deepEqual(forumNewTopicTarget(items, null), { categoryId: null });
  assert.deepEqual(forumNewTopicTarget(items, selected.toUpperCase()), { categoryId: selected });
  assert.equal(forumNewTopicTarget(items, 'missing'), null);
  assert.equal(forumNewTopicTarget([{ id: first }], selected), null);
});

test('other topics use the admitted category page, canonical routes and the original return context', () => {
  const category = '550e8400-e29b-41d4-a716-446655440000';
  const id = (n) => `550e8400-e29b-41d4-a716-${String(n).padStart(12, '0')}`;
  const item = (n, categoryId = category) => ({
    id: id(n), categoryId, effectiveLocale: 'ru', slug: `topic-${n}`, title: `Topic ${n}`,
  });
  const current = item(1);
  const rows = forumRelatedTopics([
    current, item(2, 'other'), { ...item(3), slug: '../wrong' }, item(4), item(4),
    item(5), item(6), item(7), item(8), item(9),
  ], current, { category, search: 'R&D', tab: 'solved' });
  assert.deepEqual(rows.map(({ topic }) => topic.title), ['Topic 4', 'Topic 5', 'Topic 6', 'Topic 7', 'Topic 8']);
  const url = new URL(rows[0].href, 'https://store.invalid');
  assert.equal(url.pathname, '/ru/forum/t/550e8400e29b41d4/topic-4');
  assert.equal(url.searchParams.get('feedCategory'), category);
  assert.equal(url.searchParams.get('feedSearch'), 'R&D');
  assert.equal(url.searchParams.get('feedTab'), 'solved');
  assert.deepEqual(forumRelatedTopics([current, item(2, 'other')], current, {}), []);
});

test('active outline entries reveal themselves inside the list, never by scrolling the page', () => {
  for (const [top, bottom, itemTop, itemBottom, delta] of [
    [100, 300, 140, 160, 0],
    [100, 300, 80, 110, -20],
    [100, 300, 280, 330, 30],
    [100, 300, 180, 550, 80],
    [100, 300, 100, 450, 0],
    [100, 100, 110, 130, 0],
  ]) {
    assert.equal(tocScrollDelta(top, bottom, itemTop, itemBottom), delta);
  }
  assert.equal(tocScrollDelta(0, 200, NaN, 20), 0);
  const nextToc = readFileSync(new URL('../../../../src/shared/ui/table-of-contents.tsx', import.meta.url), 'utf8');
  const leptosToc = readFileSync(new URL('../../../../../../crates/ui/rustok-ui/leptos/src/toc.rs', import.meta.url), 'utf8');
  assert.match(nextToc, /if \(activeItemId === undefined \|\| headings.length < minHeadings\) return/);
  assert.match(nextToc, /revealScrollportItem\(list,/);
  assert.match(leptosToc, /if let Some\(active\) = active_item_id/);
  assert.match(leptosToc, /list_ref.try_get_untracked\(\).flatten\(\)/);
  assert.match(leptosToc, /list.set_scroll_top\(/);
  assert.doesNotMatch(leptosToc, /scroll_into_view\(/);
});

test('forum outline highlights the same visible post as the reading timeline', () => {
  const loaded = [{ id: 'a' }, { id: 'b' }];
  assert.equal(forumThreadActiveAnchor(loaded, 1), 'forum-thread-top');
  assert.equal(forumThreadActiveAnchor(loaded, 2), threadReplyAnchor('a'));
  assert.equal(forumThreadActiveAnchor(loaded, 3), threadReplyAnchor('b'));
  assert.equal(forumThreadActiveAnchor(loaded, 4), 'forum-thread-top');
  assert.equal(forumThreadActiveAnchor(loaded, 2.5), 'forum-thread-top');
  assert.equal(forumThreadActiveAnchor([], 2), 'forum-thread-top');
  assert.equal(forumThreadActiveAnchor([...loaded, { id: 'c' }], 3), threadReplyAnchor('b'));

  const next = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const nextToc = readFileSync(new URL('../../../../src/shared/ui/table-of-contents.tsx', import.meta.url), 'utf8');
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  const leptosToc = readFileSync(new URL('../../../../../../crates/ui/rustok-ui/leptos/src/toc.rs', import.meta.url), 'utf8');
  assert.match(next, /activeItemId=\{forumThreadActiveAnchor\(visibleReplies, navigation.currentPost\)\}/);
  assert.match(nextToc, /const activeId = activeItemId \?\? observedId/);
  assert.match(nextToc, /if \(activeItemId !== undefined \|\| headings.length/);
  assert.match(leptos, /active_item_id=Signal::from\(active_outline_id\)/);
  assert.match(leptos, /let active_outline_id = Memo::new/);
  assert.match(leptosToc, /active_item_id: Option<Signal<String>>/);
  assert.match(leptosToc, /toc_item_classes\(level, is_active.get\(\)\)/);
  assert.match(leptosToc, /aria-current=move \|\| is_active.get\(\).then_some\("location"\)/);
});

test('outline adds only loaded replies and keeps post links stable as pages append', () => {
  const first = forumThreadOutline([{ id: 'a', isSolution: false }], 'Design', 'Replies', 'Accepted answer');
  const next = forumThreadOutline([{ id: 'a', isSolution: false }, { id: 'b', isSolution: true }], 'Design', 'Replies', 'Accepted answer');
  assert.deepEqual(next.items.slice(0, first.items.length), first.items);
  assert.deepEqual(next.items.map(({ id }) => id), [
    'forum-thread-top', 'forum-thread-replies', threadReplyAnchor('a'), threadReplyAnchor('b'),
  ]);
  assert.equal(next.postNumbers.get('a'), 2);
  assert.equal(next.postNumbers.get('hidden'), undefined);
  assert.deepEqual(first.items.map(item => item.text), ['Design', 'Replies', '#2']);
  assert.deepEqual(next.items.map(item => item.text), ['Design', 'Replies', '#2', '#3 · Accepted answer']);
  assert.equal(forumThreadOutline([], 'Design', 'Replies', 'Accepted answer').items.length, 1);
});

test('reply permalinks use the owner route and normalize validated UUID anchors', () => {
  const topic = { id: '550e8400-e29b-41d4-a716-446655440000', effectiveLocale: 'ru', slug: 'updates' };
  const id = '11111111-2222-7333-8444-555555555555';
  assert.equal(forumReplyHref(topic, id), `/ru/forum/t/550e8400e29b41d4/updates?reply=${id}`);
  assert.equal(forumReplyHref({ ...topic, slug: '../other' }, id), undefined);
  assert.equal(isForumReplyId(id), true);
  assert.equal(isForumReplyId('00000000-0000-0000-0000-000000000000'), false);
  assert.equal(focusForumReplyPost(id, null), false);
  assert.equal(focusForumReplyPost(id + ']", *', { querySelector: () => assert.fail('invalid selectors must not be evaluated') }), false);
});

test('category links keep a validated tag separate from canonical identity', () => {
  const id = '550e8400-e29b-41d4-a716-446655440000';
  const base = '/ru/modules/forum';
  const category = { id: 'my-category', effectiveLocale: 'ru', slug: 'releases' };
  const path = '/ru/forum/c/releases';
  assert.equal(forumCategoryLink(category, base, id), `${path}?tag=${id}`);
  assert.equal(forumCategoryLink(category, base, id, ' R&D '), `${path}?tag=${id}&search=R%26D`);
  assert.equal(forumCategoryLink(category, base, id, ' R&D ', 'solved'), `${path}?tag=${id}&search=R%26D&tab=solved`);
  assert.equal(forumCategoryLink(category, base, undefined, undefined, 'top'), `${path}?tab=top`);
  assert.equal(forumCategoryLink(category, base, undefined, ' release notes '), `${path}?search=release+notes`);
  assert.equal(forumCategoryLink(category, base), path);
  assert.equal(forumCategoryLink({ ...category, slug: '' }, base, id), `${base}?category=my-category&tag=${id}`);
  assert.equal(forumCategoryLink({ ...category, slug: '' }, base, id, ' R&D '), `${base}?category=my-category&tag=${id}&search=R%26D`);
  assert.equal(forumTagHref(`${path}?tag=old&view=topics&tag=other#feed`, id.toUpperCase()), `${path}?tag=${id}&view=topics#feed`);
  assert.equal(forumTagHref(path, id + '&topic=other'), path);
});

test('the category host forwards tag selection through render and canonical redirects', () => {
  const source = readFileSync(new URL('../../../../src/app/[locale]/forum/c/[slug]/page.tsx', import.meta.url), 'utf8');
  assert.match(source, /normalizeForumTagId\(typeof tag === 'string'/);
  assert.match(source, /forumTagHref\(href, tagId\)/);
  assert.match(source, /forumSearchHref\(forumTagHref\(href, tagId\), query\)/);
  assert.match(source, /forumFeedTabHref\(.+, activeTab\)/);
  assert.match(source, /renderForumIndex\(locale, \{ category: canonical\.categoryId, tag: tagId, search: query, tab: activeTab \}\)/);
});

test('search links keep category and tag scope without interpreting user text as query parameters', () => {
  const id = '550e8400-e29b-41d4-a716-446655440000';
  const base = `/ru/forum/c/releases?tag=${id}&search=old&search=stale#feed`;
  const result = new URL(forumSearchHref(base, '  R&D + #релиз  '), 'https://store.invalid');
  assert.equal(result.pathname, '/ru/forum/c/releases');
  assert.equal(result.hash, '#feed');
  assert.deepEqual([...result.searchParams], [['tag', id], ['search', 'R&D + #релиз']]);
  assert.equal(forumFeedTabHref(base, 'solved'), `/ru/forum/c/releases?tag=${id}&search=old&search=stale&tab=solved#feed`);
  assert.equal(forumFeedTabHref(base, 'top&reply=other'), base);
  assert.equal(forumSearchHref('/ru/forum/c/releases', '  '), '/ru/forum/c/releases');
  assert.equal(normalizeForumSearch('İ'.repeat(100)), 'İ'.repeat(100));
  assert.equal(normalizeForumSearch('İ'.repeat(101)), undefined);
  assert.equal(normalizeForumSearch('🙂'.repeat(200)), '🙂'.repeat(200));
  assert.equal(normalizeForumSearch('🙂'.repeat(201)), undefined);
});

test('topic feed context cannot replace the topic or reply identity', () => {
  const category = '550e8400-e29b-41d4-a716-446655440000';
  const tag = '11111111-2222-7333-8444-555555555555';
  const search = 'release & #notes';
  const topicHref = `/ru/forum/t/550e8400e29b41d4/releases?reply=${tag}`;
  const target = new URL(forumTopicFeedHref(topicHref, { category, tag, search, tab: 'solved' }), 'https://store.invalid');
  assert.equal(target.pathname, '/ru/forum/t/550e8400e29b41d4/releases');
  assert.deepEqual([...target.searchParams], [
    ['reply', tag], ['feedCategory', category], ['feedTag', tag], ['feedSearch', search], ['feedTab', 'solved'],
  ]);
  assert.equal(forumFeedReturnHref('/ru/modules/forum', {
    category: target.searchParams.get('feedCategory'), tag: target.searchParams.get('feedTag'),
    search: target.searchParams.get('feedSearch'), tab: target.searchParams.get('feedTab'),
  }), `/ru/modules/forum?category=${category}&tag=${tag}&search=release+%26+%23notes&tab=solved`);
  assert.equal(forumFeedReturnHref('/ru/modules/forum', { category: '//external', tag: 'hidden' }), undefined);
  assert.equal(forumFeedReturnHref('/ru/modules/forum', { tab: 'unread' }), '/ru/modules/forum?tab=unread');
  assert.equal(forumFeedReturnHref('/ru/modules/forum', { tab: 'latest' }), undefined);
  assert.equal(normalizeForumFeedTab('top'), 'top');
  assert.equal(normalizeForumFeedTab('unread&topic=other'), 'latest');
  assert.equal(forumTopicShareHref(target.href), `https://store.invalid${topicHref}`);
});

test('clearing URL-backed search keeps the current category and tag', () => {
  const category = '550e8400-e29b-41d4-a716-446655440000';
  const tag = '11111111-2222-7333-8444-555555555555';
  const href = forumFeedReturnHref('/ru/modules/forum', { category, tag });
  assert.equal(href, `/ru/modules/forum?category=${category}&tag=${tag}`);
  assert.equal(forumFeedTabHref(href, 'top'), `${href}&tab=top`);
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  assert.match(feed, /href=\{clearSearchHref\} replace=\{true\}/);
  assert.match(feed, /href=\{resetFiltersHref\} replace=\{true\}/);
});

test('an empty tag selection is not an empty forum and has its own recovery link', () => {
  const tag = '550e8400-e29b-41d4-a716-446655440000';
  assert.equal(hasTopicFeedNarrowing('latest', '', tag), true);
  assert.equal(hasTopicFeedNarrowing('latest', ''), false);
  assert.equal(hasTopicFeedNarrowing('top', ' '), false);
  assert.equal(hasTopicFeedNarrowing('solved', ''), true);
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  assert.match(feed, /topics\.length === 0 && hasSpecificMatchFilter/);
  assert.match(feed, /href=\{clearTagHref\}/);
});

test('both read-only and personalized feeds request the card tag preview', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  for (const name of ['STOREFRONT_TOPICS_QUERY', 'STOREFRONT_UNREAD_TOPICS_QUERY']) {
    const operation = api.split(`const ${name} = \``)[1]?.split('`')[0];
    assert.match(operation ?? '', /tagTerms \{ id name \}/);
  }
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  assert.match(feed, /topic\.tagTerms\.map/);
});

test('card tag links replace the tag and preserve the applied feed scope without opening preview', () => {
  const prior = '550e8400-e29b-41d4-a716-446655440000';
  const tag = '11111111-2222-7333-8444-555555555555';
  const url = new URL(forumFeedHref(`/ru/forum/c/releases?tag=${prior}`, tag, ' R&D #релиз ', 'solved'), 'https://store.invalid');
  assert.equal(url.pathname, '/ru/forum/c/releases');
  assert.deepEqual([...url.searchParams], [['tag', tag], ['search', 'R&D #релиз'], ['tab', 'solved']]);
  const category = forumFeedReturnHref('/ru/modules/forum', { category: prior });
  assert.equal(forumFeedHref(category, tag), `/ru/modules/forum?category=${prior}&tag=${tag}`);
  const section = readFileSync(new URL('./forum-section.tsx', import.meta.url), 'utf8');
  assert.match(section, /feedHref=\{categoryHref\}/);
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  assert.match(feed, /href=\{forumFeedHref\(feedHref, id, searchQuery, activeTab\)\}[\s\S]*?onClick=\{event => event\.stopPropagation\(\)\}/);
});

test('all topics clears only the category and retains applied filters in both storefronts', () => {
  const tag = '11111111-2222-7333-8444-555555555555';
  const index = '/ru/modules/forum';
  const url = new URL(forumFeedHref(index, tag, ' R&D ', 'unread'), 'https://store.invalid');
  assert.equal(url.pathname, index);
  assert.deepEqual([...url.searchParams], [['tag', tag], ['search', 'R&D'], ['tab', 'unread']]);
  const rail = readFileSync(new URL('./category-rail.tsx', import.meta.url), 'utf8');
  assert.match(rail, /href=\{forumFeedHref\(indexHref, tagId, search, tab\)\}/);
  assert.match(rail, /aria-current=\{!selectedCategoryId \? 'page' : undefined\}/);
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.match(leptos, /let all_topics_href = search.with_value\(\|query\| \{\s*forum_storefront_feed_href\(&module_route_base, tag_id, query.as_deref\(\), feed_tab\)/);
  assert.match(leptos, /href=all_topics_href\s+aria-current=all_topics_active.then_some\("page"\)/);
  assert.match(leptos, /let all_topics_active = selected_category_id.is_none\(\)/);
});

test('tag links in preview and standalone topics keep the original feed when known', () => {
  const prior = '550e8400-e29b-41d4-a716-446655440000';
  const tag = '11111111-2222-7333-8444-555555555555';
  const index = '/ru/modules/forum';
  const returnHref = forumFeedReturnHref(index, { category: prior, tag: prior, search: 'release & notes', tab: 'unread' });
  assert.equal(forumTagHref(returnHref ?? index, tag), `${index}?category=${prior}&tag=${tag}&search=release+%26+notes&tab=unread`);
  assert.equal(forumTagHref(index, tag), `${index}?tag=${tag}`);
  const section = readFileSync(new URL('./forum-section.tsx', import.meta.url), 'utf8');
  assert.match(section, /<ThreadPanel\s+feedHref=\{forumFeedHref\(categoryHref, tagId, normalizedSearchQuery, activeTab\)\}/);
  const preview = readFileSync(new URL('./thread-panel.tsx', import.meta.url), 'utf8');
  assert.match(preview, /<TopicTags[^>]+feedHref=\{feedHref\}/);
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  assert.match(detail, /<TopicTags[^>]+feedHref=\{discussionHref\}/);
  const tags = readFileSync(new URL('./topic-tags.tsx', import.meta.url), 'utf8');
  assert.match(tags, /href=\{forumTagHref\(feedHref, id\)\}/);
});

test('topic breadcrumbs switch categories without discarding the originating filters', () => {
  const tag = '11111111-2222-7333-8444-555555555555';
  const base = '/ru/modules/forum';
  const category = { id: '550e8400-e29b-41d4-a716-446655440000', effectiveLocale: 'ru', slug: 'releases' };
  const path = '/ru/forum/c/releases';
  assert.equal(forumCategoryLink(category, base, tag, 'release & notes', 'solved'), `${path}?tag=${tag}&search=release+%26+notes&tab=solved`);
  assert.equal(forumCategoryLink(category, base), path);
  const host = readFileSync(new URL('../../../../src/app/[locale]/forum/t/[...slug]/page.tsx', import.meta.url), 'utf8');
  assert.match(host, /<TopicDetailView[\s\S]*?categoryFilters=\{categoryFilters\}/);
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const root = { id: 'root', effectiveLocale: 'ar', slug: 'community', name: 'مجتمع' };
  const leaf = { ...category, name: 'Релизы', parentId: root.id };
  const filters = { tag, search: 'release & notes', tab: 'solved' };
  const topic = { id: 'topic', title: 'Discussion', effectiveLocale: 'en' };
  const trail = forumBreadcrumbTrail(base, 'Forum', [leaf, root], leaf.id, filters, topic);
  assert.deepEqual(trail.map(item => item.label), ['Forum', 'مجتمع', 'Релизы', 'Discussion']);
  assert.equal(trail[1].lang, 'ar');
  assert.equal(trail[1].href, '/ar/forum/c/community?tag=' + tag + '&search=release+%26+notes&tab=solved');
  assert.equal(trail[2].href, path + '?tag=' + tag + '&search=release+%26+notes&tab=solved');
  assert.equal(trail[3].current, true);
  assert.equal(trail[3].href, undefined);
  const listing = forumBreadcrumbTrail(base, 'Forum', [leaf, root], leaf.id, filters);
  assert.equal(listing.at(-1).current, true);
  assert.equal(listing.at(-1).href, undefined);
  assert.deepEqual(forumBreadcrumbTrail(base, 'Forum', [leaf], leaf.id, filters, topic).map(item => item.label),
    ['Forum', 'Релизы', 'Discussion']);
  assert.match(detail, /forumBreadcrumbTrail\(indexHref,[\s\S]*?categoryFilters \?\? \{\}, topic\)/);
  assert.match(detail, /back=\{\{ href: discussionHref/);
  assert.match(detail, /slots\.breadcrumbs \? createPortal/);
  const section = readFileSync(new URL('./forum-section.tsx', import.meta.url), 'utf8');
  assert.match(section, /slots\.breadcrumbs \? createPortal/);
  const breadcrumb = readFileSync(new URL('./forum-breadcrumbs.tsx', import.meta.url), 'utf8');
  assert.match(breadcrumb, /aria-current=\{item\.current \? 'page' : undefined\}/);
  assert.match(breadcrumb, /<bdi lang=\{item\.lang\} dir="auto"/);
  const leptos = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  assert.match(leptos, /back: discussion_href\.clone\(\)\.map/);
  assert.match(leptos, /<\/Suspense>[\s\S]*?data-rustok-forum-part-source="breadcrumbs-v1"/);
  assert.match(leptos, /\(!block_layout\.breadcrumbs\)\.then\(\|\| view! \{ <ForumBreadcrumbs trail/);
  assert.match(leptos, /aria-current=item\.current\.then_some\("page"\)/);
});

test('a tag URL carries a taxonomy UUID rather than the displayed label', () => {
  const id = '550e8400-e29b-41d4-a716-446655440000';
  assert.equal(normalizeForumTagId(id.toUpperCase()), id);
  for (const invalid of ['rust', id + '&topic=other', '00000000-0000-0000-0000-000000000000']) {
    assert.equal(normalizeForumTagId(invalid), undefined);
  }
});

test('preview and standalone parent links target only loaded replies', () => {
  const loaded = [{ id: 'a' }, { id: 'b' }];
  const link = { href: '#forum-reply-a', number: 2 };
  assert.deepEqual(forumThreadParentLink('a', forumThreadPostNumbers(loaded)), link);
  const outline = forumThreadOutline([...loaded, { id: 'c' }].map(reply => ({ ...reply, isSolution: false })), 'Design', 'Replies', 'Accepted answer');
  assert.deepEqual(forumThreadParentLink('a', outline.postNumbers), link);
  assert.equal(forumThreadParentLink('unavailable', outline.postNumbers), undefined);
  assert.equal(forumThreadParentLink(null, outline.postNumbers), undefined);
  for (const component of ['thread-panel.tsx', 'topic-detail-view.tsx']) {
    const source = readFileSync(new URL(component, import.meta.url), 'utf8');
    assert.match(source, /<ThreadParentLink parentId=\{reply\.parentReplyId\} postNumbers=\{postNumbers\}/);
    assert.match(source, /id=\{threadReplyAnchor\(reply\.id\)\}/);
  }
  const component = readFileSync(new URL('./thread-parent-link.tsx', import.meta.url), 'utf8');
  assert.match(component, /if \(!link\) return null/);
  assert.match(component, /href=\{link\.href\}/);
});

test('a topic card opens its replies without losing the list return query', () => {
  const category = '550e8400-e29b-41d4-a716-446655440000';
  const base = '/ru/forum/t/topic#forum-thread-replies';
  const url = new URL(forumTopicFeedHref(base, { category, search: 'release notes', tab: 'solved' }), 'https://store.invalid');
  assert.equal(url.hash, '#forum-thread-replies');
  assert.deepEqual([...url.searchParams], [['feedCategory', category], ['feedSearch', 'release notes'], ['feedTab', 'solved']]);
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  assert.match(feed, /topicHref && topic\.replyCount > 0/);
  assert.match(feed, /href=\{\`\$\{topicHref\}#\$\{THREAD_REPLIES\}\`\}/);
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  assert.match(detail, /<h2 id=\{THREAD_REPLIES\}[^>]*>/);
  assert.match(detail, /visibleReplies\.map\(\(reply, idx\) =>/);
});

test('topic feed uses the canonical owner locale and rejects invalid routes', () => {
  const topic = { id: '550e8400-e29b-41d4-a716-446655440000', slug: 'first-run-faq', effectiveLocale: 'ru' };
  const route = forumTopicHref(topic);
  assert.equal(route, '/ru/forum/t/550e8400e29b41d4/first-run-faq');
  assert.equal(forumTopicFeedHref(route, { tab: 'solved' }), route + '?feedTab=solved');
  assert.equal(forumTopicHref({ ...topic, slug: '../other' }), undefined);
  assert.equal(forumTopicHref({ ...topic, id: 'invalid' }), undefined);
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  assert.match(feed, /forumTopicHref\(topic\)/);
  assert.match(feed, /forumTopicFeedHref\(topicRoute, feedContext\)/);
  assert.doesNotMatch(feed, /\$\{locale\}\/forum\/t\/\$\{topic\.id\}/);
});

test('the solved badge opens the accepted reply and preserves the return feed', () => {
  const thread = { id: '550e8400-e29b-41d4-a716-446655440000', slug: 'releases', effectiveLocale: 'ru' };
  const accepted = '11111111-2222-7333-8444-555555555555';
  const route = forumReplyHref(thread, accepted);
  assert.equal(route, `/ru/forum/t/550e8400e29b41d4/releases?reply=${accepted}`);
  const url = new URL(forumTopicFeedHref(route, { category: thread.id, tab: 'solved' }), 'https://store.invalid');
  assert.deepEqual([...url.searchParams], [['reply', accepted], ['feedCategory', thread.id], ['feedTab', 'solved']]);
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  assert.match(feed, /isForumReplyId\(topic\.solutionReplyId\)/);
  assert.match(feed, /forumTopicFeedHref\(solutionRoute, feedContext\)/);
  assert.match(feed, /<Link href=\{solutionHref\}[^>]*jumpToSolution/);
});

test('back to discussions uses the visible source category’s current route', () => {
  const index = '/ru/forum';
  const category = '550e8400-e29b-41d4-a716-446655440000';
  const tag = '11111111-2222-7333-8444-555555555555';
  const feed = { category, tag, search: 'R&D', tab: 'unread' };
  const visible = [{ id: category, effectiveLocale: 'ru', slug: 'release-notes' }];
  assert.equal(forumDiscussionReturnHref(index, visible, feed),
    `${index}/c/release-notes?tag=${tag}&search=R%26D&tab=unread`);
  assert.equal(forumDiscussionReturnHref(index, [], feed),
    `${index}?category=${category}&tag=${tag}&search=R%26D&tab=unread`);
  assert.equal(forumDiscussionReturnHref(index, visible, {}), index);
});

test('a forum outline is collapsed on mobile, stays open on desktop and re-reveals its active item', () => {
  const next = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const toc = readFileSync(new URL('../../../../src/shared/ui/table-of-contents.tsx', import.meta.url), 'utf8');
  const host = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/ui/rustok-ui/leptos/src/toc.rs', import.meta.url), 'utf8');
  assert.match(next, /<TableOfContents[^>]+collapseOnMobile/);
  assert.match(toc, /collapseOnMobile = false/);
  assert.match(toc, /const \[mobileOpen, setMobileOpen\] = useState\(false\)/);
  assert.match(toc, /aria-expanded=\{mobileOpen\}/);
  assert.match(toc, /collapseOnMobile && !mobileOpen \? "hidden lg:block"/);
  assert.match(toc, /new ResizeObserver\(revealCurrent\)/);
  assert.match(toc, /revealScrollportItem\(list,/);
  const helper = readFileSync(new URL('../../../../src/shared/ui/table-of-contents-scroll.ts', import.meta.url), 'utf8');
  assert.match(helper, /list.clientHeight === 0/);
  assert.match(host, /let outline_open = RwSignal::new\(false\)/);
  assert.match(host, /<TableOfContents[^>]+mobile_open=outline_open/);
  assert.ok(host.indexOf('let outline_open = RwSignal::new(false)') < host.indexOf('mobile_open=outline_open'));
  assert.match(native, /mobile_open: Option<RwSignal<bool>>/);
  assert.match(native, /aria-expanded=move \|\| open.get\(\).to_string\(\)/);
  assert.match(native, /format!\("\{list_class\} hidden lg:block"\)/);
  assert.match(native, /let _ = mobile_open.map\(\|open\| open.get\(\)\)/);
  assert.match(native, /list.client_height\(\) == 0/);
});

test('mobile category rail shows the selected section without moving the entire feed down', () => {
  const next = readFileSync(new URL('./category-rail.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  const rail = native.slice(native.indexOf('fn ForumCategoryRail('), native.indexOf('fn ForumThreadPanel('));
  for (const source of [next, rail]) {
    assert.match(source, /max-h-\[50vh\]/);
    assert.match(source, /xl:max-h-\[65vh\]/);
    assert.match(source, /overflow-y-auto pe-1/);
    assert.match(source, /xl:hidden/);
    assert.match(source, /xl:block/);
  }
  assert.match(next, /const \[mobileOpen, setMobileOpen\] = useState\(false\)/);
  assert.match(next, /categories.find\(\(category\) => category.id === selectedCategoryId\)/);
  assert.match(next, /aria-expanded=\{mobileOpen\}/);
  assert.match(next, /selectedCategory\?\.name \?\? forum\('categories'\)/);
  assert.equal((next.match(/onClick=\{\(\) => setMobileOpen\(false\)\}/g) ?? []).length, 2);
  assert.match(rail, /let mobile_open = RwSignal::new\(false\)/);
  assert.match(rail, /items.iter\(\).find\(\|item\| &item.id == id\)/);
  assert.match(rail, /aria-expanded=move \|\| mobile_open.get\(\).to_string\(\)/);
  assert.equal((rail.match(/on:click=move \|_\| mobile_open.set\(false\)/g) ?? []).length, 2);
});

test('shared scrollport reveal brings the selected category into view without page scrolling', () => {
  const selector = ':scope > a[aria-current="page"]';
  let top = 200, bottom = 240;
  const list = {
    clientHeight: 100,
    scrollHeight: 400,
    scrollTop: 40,
    clientTop: 2,
    getBoundingClientRect: () => ({ top: 50 }),
    querySelector: (value) => {
      assert.equal(value, selector);
      return { getBoundingClientRect: () => ({ top, bottom }) };
    },
  };
  revealScrollportItem(list, selector);
  assert.equal(list.scrollTop, 128);
  top = 80; bottom = 100;
  revealScrollportItem(list, selector);
  assert.equal(list.scrollTop, 128);
  top = 30; bottom = 60;
  revealScrollportItem(list, selector);
  assert.equal(list.scrollTop, 106);
  list.clientHeight = 0;
  revealScrollportItem(list, selector);
  assert.equal(list.scrollTop, 106);
  const next = readFileSync(new URL('./category-rail.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  const rail = native.slice(native.indexOf('fn ForumCategoryRail('), native.indexOf('fn ForumThreadPanel('));
  assert.match(next, /revealScrollportItem\(list, ':scope > a\[aria-current="page"\]'\)/);
  assert.match(next, /\[mobileOpen, selectedCategoryId, categories\]/);
  assert.match(next, /resize.disconnect\(\)/);
  assert.match(rail, /category_list_ref.try_get_untracked\(\).flatten\(\)/);
  assert.match(rail, /reveal_scrollport_item\(/);
  assert.ok(rail.includes(':scope > a[aria-current="page"]'));
  assert.doesNotMatch(rail, /scroll_into_view\(/);
});

test('category rail isolates authored language and uses the overview count and fallback labels', () => {
  const next = readFileSync(new URL('./category-rail.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  const rail = native.slice(native.indexOf('fn ForumCategoryRail('), native.indexOf('fn ForumThreadPanel('));
  assert.match(next, /<bdi lang=\{category.effectiveLocale\} dir="auto"/);
  assert.match(next, /lang=\{description \? category.effectiveLocale : undefined\}/);
  assert.match(next, /description \?\? forum\('noSectionDescription'\)/);
  assert.match(next, /forum\('categoryTopicCount', \{ count: category.topicCount \}\)/);
  assert.match(next, /forum\('categoryTotalCount', \{ count: total \}\)/);
  assert.match(rail, /"forum.categories.overviewTopicCount"/);
  assert.match(rail, /i64::from\(card.topic_count\)/);
  assert.match(rail, /"forum.categories.overviewTotalsHint"/);
  assert.match(rail, /"forum.categories.grid"/);
  assert.match(rail, /"forum.categories.openMatrix"/);
  for (const language of ['en', 'ru', 'ar']) {
    const catalog = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/locales/' + language + '.ftl', import.meta.url), 'utf8');
    assert.match(catalog, /^forum-categories-grid = .+$/m);
    assert.match(catalog, /^forum-categories-openMatrix = .+$/m);
  }
});

test('feed controls wrap by available column width and expose the active filter', () => {
  const next = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/topic_feed.rs', import.meta.url), 'utf8');
  const controls = native.slice(native.indexOf('pub fn ForumFeedControls('));
  for (const source of [next, controls]) {
    assert.ok(source.includes('grid-cols-[repeat(auto-fit,minmax(min(100%,7rem),1fr))]'));
    assert.match(source, /role="group"/);
    assert.match(source, /aria-pressed=/);
    assert.doesNotMatch(source, /min-w-48/);
  }
  for (const tab of ['latest', 'top', 'unread', 'solved']) {
    assert.ok(next.includes("aria-pressed={activeTab === '" + tab + "'}"));
  }
  assert.match(next, /const canResetLocalFilters = activeTab !== 'latest' \|\| hasSearch/);
  assert.match(next, /\{\(searchHref \|\| canResetLocalFilters\) && \(/);
  assert.match(next, /absolute end-2.5/);
  assert.match(next, /absolute start-3/);
  assert.match(next, /ps-9 pe-8/);
  assert.match(controls, /aria-label=search_label.clone\(\)/);
  assert.match(controls, /selection.update\(\|value\| value.search = Some\(search_draft.get_untracked\(\)\)\)/);
  assert.match(controls, /w-full min-w-0 flex-1 rounded-xl/);
  assert.match(controls, /<ForumFilterReset/);
});

test('feed topic cards use compact author identity and keep reply links outside the title column', () => {
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  const badge = readFileSync(new URL('./member-card.tsx', import.meta.url), 'utf8');
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/topic_feed.rs', import.meta.url), 'utf8');
  const nativeBadge = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/member_card.rs', import.meta.url), 'utf8');
  assert.match(feed, /<AuthorBadge authorId=\{topic.authorId\} compact \/>/);
  assert.match(badge, /compact = false/);
  assert.match(badge, /if \(compact\) \{/);
  assert.match(badge, /initials=\{initials\} decorative/);
  assert.match(feed, /<bdi lang=\{topic.effectiveLocale\} dir="auto">\{topic.title\}/);
  assert.doesNotMatch(detail, /<AuthorBadge[^>]+compact/);
  assert.match(native, /<ForumAuthorBadge author_id compact=true/);
  assert.match(nativeBadge, /#\[prop\(default = false\)\] compact: bool/);
  assert.match(nativeBadge, /if compact \{/);
  for (const source of [feed, native]) {
    assert.match(source, /mt-3 flex min-w-0 flex-wrap items-center justify-between gap-2 border-t/);
    assert.match(source, /h-14 w-20 shrink-0 rounded-lg object-cover/);
    assert.match(source, /inline-flex max-w-full flex-wrap items-center gap-1.5 rounded-full border/);
    assert.doesNotMatch(source, /mt-1 block text-2xl font-semibold text-foreground/);
  }
});

test('Leptos all-topics transport does not silently select the first visible category', () => {
  const graphql = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/transport/graphql_adapter.rs', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs', import.meta.url), 'utf8');
  const graphqlScope = graphql.slice(graphql.indexOf('let resolved_category_id ='), graphql.indexOf('let personalized =', graphql.indexOf('let resolved_category_id =')));
  const nativeScope = native.slice(native.indexOf('let requested_category_id ='), native.indexOf('let topic_filter =', native.indexOf('let requested_category_id =')));
  assert.match(graphqlScope, /selected_category_id.or_else/);
  assert.match(graphqlScope, /selected_topic\s+\.as_ref\(\)\s+\.map\(\|topic\| topic.category_id.clone\(\)\)/);
  assert.doesNotMatch(graphqlScope, /categories.items.first\(\)/);
  assert.match(nativeScope, /requested_category_id\s+\.or_else\(\|\| selected_topic.as_ref\(\).map\(\|topic\| topic.category_id\)\)/);
  assert.match(nativeScope, /load_audience_visible_category/);
  assert.match(nativeScope, /let resolved_category_id = exact_selected_category.as_ref\(\).map\(\|category\| category.id\)/);
  assert.doesNotMatch(nativeScope, /categories.first\(\)/);
});

test('forum category and topic routes mount independent Pages publications', () => {
  const index = readFileSync(new URL('../../../../src/features/section-home/forum-index.tsx', import.meta.url), 'utf8');
  const topic = readFileSync(new URL('../../../../src/app/[locale]/forum/t/[...slug]/page.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../apps/storefront/src/lib.rs', import.meta.url), 'utf8');
  assert.match(index, /\? "FORUM_CATEGORY" : "FORUM"/);
  assert.match(index, /<PublishedSectionHome section=\{section\}/);
  assert.match(index, /forumWorkspace=\{workspace\}/);
  assert.match(index, /<ForumSection/);
  assert.match(topic, /<PublishedSectionHome section="FORUM_TOPIC"/);
  assert.match(topic, /<TopicDetailView/);
  assert.match(topic, /forumWorkspace=\{workspace\}/);
  assert.ok(topic.indexOf('if (!topic)') < topic.indexOf('<PublishedSectionHome section="FORUM_TOPIC"'));
  const binding = native.slice(native.indexOf('fn section_home_for_document('), native.indexOf('struct SectionDocumentLinks'));
  assert.match(binding, /StorefrontSection::ForumCategory/);
  assert.match(binding, /StorefrontSection::ForumTopic/);
  assert.match(binding, /enabled\(section.module_slug\(\)\)/);
});

test('published category and topic feed slots reuse the same route workspace', () => {
  const next = readFileSync(new URL('./forum-section.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  const portal = readFileSync(new URL('../../../rustok-pages/src/components/published-forum-workspace-portal.tsx', import.meta.url), 'utf8');
  assert.match(next, /useForumLayoutSlots\(\)/);
  assert.match(next, /createPortal\(<div lang=\{locale\}>\{categoryDirectory\}<\/div>, slots.categories\)/);
  assert.match(next, /createPortal\(<div lang=\{locale\}>\{topicFeed\}<\/div>, slots.topics\)/);
  const targets = readFileSync(new URL('../../../rustok-pages/src/components/forum-workspace-targets.ts', import.meta.url), 'utf8');
  assert.match(portal, /<ForumLayoutSlots.Provider value=\{placement\?\.targets \?\? \{\}\}>/);
  assert.match(portal, /selectForumWorkspaceTargets\(body, admission.targets, allowParts, allowThreadParts\)/);
  assert.match(targets, /"categories-v1": "categories"/);
  assert.match(targets, /"topics-v1": "topics"/);
  assert.match(targets, /allowParts && listing.has\(key\)/);
  assert.match(native, /block_layout.categories.then\(\|\| view!/);
  assert.match(native, /data-rustok-forum-part-source=block_layout.topics.then_some\("topics-v1"\)/);
  assert.match(native, /topics=topics_page/);
});

test('published topic parts stay in the current thread, even in separate layout slots', () => {
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  const portal = readFileSync(new URL('../../../rustok-pages/src/components/published-forum-workspace-portal.tsx', import.meta.url), 'utf8');
  const targets = readFileSync(new URL('../../../rustok-pages/src/components/forum-workspace-targets.ts', import.meta.url), 'utf8');
  assert.match(portal, /selectForumWorkspaceTargets\(body, admission.targets, allowParts, allowThreadParts\)/);
  assert.match(targets, /"opening-v1": "opening"/);
  assert.match(targets, /"replies-v1": "replies"/);
  assert.match(targets, /"outline-v1": "outline"/);
  assert.match(targets, /allowThreadParts && thread.has\(key\)/);
  assert.match(detail, /createPortal\(<div ref=\{navigation.openingRef\}/);
  assert.match(detail, /createPortal\(<div ref=\{navigation.repliesRef\}/);
  assert.match(detail, /focusForumReplyPost\(anchorId, navigation.repliesRef.current \?\? navigation.postsRef.current\)/);
  assert.match(native, /thread_reading_position\(posts_root, opening_root, replies_root, replies\)/);
  assert.match(native, /data-rustok-forum-part-source="opening-v1"/);
  assert.match(native, /data-rustok-forum-part-source="replies-v1"/);
  assert.match(native, /block_layout.outline.then_some\("outline-v1"\)/);
});

test('topic tags can move separately without losing their route filter context', () => {
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const tags = readFileSync(new URL('./topic-tags.tsx', import.meta.url), 'utf8');
  const native = readFileSync(new URL('../../../../../../crates/modules/rustok-forum/storefront/src/ui/leptos.rs', import.meta.url), 'utf8');
  const bridge = readFileSync(new URL('../../../../../../crates/modules/rustok-page-builder/storefront/assets/fly-storefront-bridge.js', import.meta.url), 'utf8');
  assert.match(detail, /const topicTags = <TopicTags terms=\{topic.tagTerms\} feedHref=\{discussionHref\}/);
  assert.match(detail, /slots.tags \? createPortal\(topicTags, slots.tags\) : topicTags/);
  assert.match(tags, /forumTagHref\(feedHref, id\)/);
  assert.match(native, /data-rustok-forum-part-source=block_layout.tags.then_some\("tags-v1"\)/);
  assert.match(native, /forum_storefront_tag_href\(&tag_feed_href, Some\(tag.id\)\)/);
  assert.match(bridge, /\["tags",\s*"opening",\s*"replies",\s*"outline",/);
});

test('native placement extracts nested tag chips before moving the opening block', () => {
  const bridge = readFileSync(new URL('../../../../../../crates/modules/rustok-page-builder/storefront/assets/fly-storefront-bridge.js', import.meta.url), 'utf8');
  const start = bridge.indexOf('  function placeForumWorkspace(script, previous) {');
  const end = bridge.indexOf('  function cartAvailable', start);
  assert.ok(start >= 0 && end > start);

  function scenario(tagsEnabled) {
    const htmlNamespace = 'http://www.w3.org/1999/xhtml';
    const node = (attrs = {}, children = []) => {
      const n = {
        attrs, children: [], parentElement: null, textContent: '',
        namespaceURI: htmlNamespace,
        getAttribute(key) { return this.attrs[key] ?? null; },
        matches(selector) { return selector.includes('aside[') && this.attrs.root === 'aside'; },
        appendChild(child) {
          if (child.parentElement) {
            child.parentElement.children = child.parentElement.children.filter((entry) => entry !== child);
          }
          this.children.push(child);
          child.parentElement = this;
        },
      };
      for (const child of children) n.appendChild(child);
      return n;
    };
    const tags = node({ 'data-rustok-forum-part-source': 'tags-v1' });
    const opening = node({ 'data-rustok-forum-part-source': 'opening-v1' }, [tags]);
    const aside = node({ root: 'aside' }, [opening]);
    const source = node({
      'data-rustok-forum-opening-enabled': 'true',
      'data-rustok-forum-tags-enabled': tagsEnabled ? 'true' : null,
    }, [aside]);
    const tagSlot = node({ 'data-rustok-forum-workspace': 'tags-v1' });
    const openingSlot = node({ 'data-rustok-forum-workspace': 'opening-v1' });
    const body = node({}, [openingSlot, tagSlot]);
    const host = node({}, [body, source]);
    host.matches = () => true;
    host.querySelectorAll = (selector) => selector.includes('data-fly-page-body') ? [body] : [source];
    const descendants = (root) => root.children.flatMap((child) => [child, ...descendants(child)]);
    const matching = (root, selector) => {
      const m = selector.match(/\[([^=]+)='([^']+)'\]/);
      return m ? descendants(root).filter((child) => child.getAttribute(m[1]) === m[2]) : [];
    };
    body.querySelectorAll = (selector) => matching(body, selector);
    source.querySelectorAll = (selector) => matching(source, selector);
    openingSlot.closest = tagSlot.closest = () => host;
    const admittedOwners = new Set();
    const mount = new Function('enabledModules', 'landingRoot', 'markOwnerSurface',
      bridge.slice(start, end) + '\nreturn placeForumWorkspace;')(
      () => new Set(['pages', 'forum']),
      () => body,
      node => admittedOwners.add(node),
    );
    mount({ nonce: 'verified', matches: () => true, parentElement: host });
    assert.equal(admittedOwners.has(opening), true);
    assert.equal(admittedOwners.has(tags), tagsEnabled);
    assert.deepEqual(openingSlot.children, [opening]);
    assert.equal(aside.hidden, true);
    assert.deepEqual(tagSlot.children, tagsEnabled ? [tags] : []);
    assert.deepEqual(opening.children, tagsEnabled ? [] : [tags]);
  }
  scenario(true);
  scenario(false);
});
