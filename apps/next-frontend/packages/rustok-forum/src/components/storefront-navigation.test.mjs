import assert from 'node:assert/strict';
import test from 'node:test';
import { forumCategoryHref, forumCategoryContext, forumReplyHref, normalizeForumTagId } from './category-route.ts';
import { isForumReplyId, focusForumReplyPost } from './reply-anchor.ts';
import { forumThreadOutline, threadReplyAnchor } from './thread-outline.ts';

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

test('outline adds only loaded replies and keeps post links stable as pages append', () => {
  const first = forumThreadOutline([{ id: 'a' }], 'Design', 'Replies');
  const next = forumThreadOutline([{ id: 'a' }, { id: 'b' }], 'Design', 'Replies');
  assert.deepEqual(next.items.slice(0, first.items.length), first.items);
  assert.deepEqual(next.items.map(({ id }) => id), [
    'forum-thread-top', 'forum-thread-replies', threadReplyAnchor('a'), threadReplyAnchor('b'),
  ]);
  assert.equal(next.postNumbers.get('a'), 2);
  assert.equal(next.postNumbers.get('hidden'), undefined);
  assert.equal(forumThreadOutline([], 'Design', 'Replies').items.length, 1);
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

test('a tag URL carries a taxonomy UUID rather than the displayed label', () => {
  const id = '550e8400-e29b-41d4-a716-446655440000';
  assert.equal(normalizeForumTagId(id.toUpperCase()), id);
  for (const invalid of ['rust', id + '&topic=other', '00000000-0000-0000-0000-000000000000']) {
    assert.equal(normalizeForumTagId(invalid), undefined);
  }
});
