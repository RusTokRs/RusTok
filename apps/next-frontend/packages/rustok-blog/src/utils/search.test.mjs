import assert from 'node:assert/strict';
import test from 'node:test';
import { parseSearchPage, canAdvanceSearchPage, mapIndexedBlogPost } from './search.ts';

test('search pagination stops at the same page cap as the request', () => {
  for (const raw of [undefined, ['2'], '2junk', '-1', '1.5', '18446744073709551616']) {
    assert.equal(parseSearchPage(raw), 1);
  }
  assert.equal(parseSearchPage(' 3 '), 3);
  assert.equal(parseSearchPage('999'), 100);
  assert.equal(canAdvanceSearchPage(1, 9, 9), false);
  assert.equal(canAdvanceSearchPage(99, 9, 1000), true);
  assert.equal(canAdvanceSearchPage(100, 9, 1000), false);
});

const item = (payload) => ({
  id: 'post', entityType: 'blog_post', sourceModule: 'blog',
  title: 'Article', locale: 'ru', payload: JSON.stringify(payload),
});

test('invalid search projection metadata fails instead of being silently erased', () => {
  for (const payload of [null, [], {slug: ' '}, {slug: 'article', tags: [1]}, {slug: 'article', tags: 'rust'}, {slug: 'article', author_name: false}, {slug: 'article', category_id: 12}]) {
    assert.throws(() => mapIndexedBlogPost(item(payload)));
  }
  assert.throws(() => mapIndexedBlogPost({...item({slug: 'article'}), sourceModule: 'forum'}));
  const mapped = mapIndexedBlogPost(item({slug: 'article', tags: ['rust'], author_id: 'author', author_name: 'Name', category_name: 'Category'}));
  assert.equal(mapped.slug, 'article');
  assert.deepEqual(mapped.tags, ['rust']);
  assert.equal(mapped.authorProfile.displayName, 'Name');
  assert.equal(mapped.categoryName, 'Category');
  assert.equal(mapIndexedBlogPost(item({slug: 'article', author_id: 'author', author_name: ' '})).authorProfile, null);
});
