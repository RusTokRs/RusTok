import assert from 'node:assert/strict';
import test from 'node:test';
import { blogArchiveHref, blogCategoryArchiveHref, blogEditorialCategoryHref, blogEditorialLatestArchive, blogLayoutHref, blogSearchCategoryScope, parseBlogArticleLayout, parseBlogListingLayout } from './layout.ts';

test('layout parsing accepts only layouts for the relevant page kind', () => {
  assert.equal(parseBlogListingLayout('compact'), 'compact');
  assert.equal(parseBlogListingLayout('sidebar-right'), 'sidebar-right');
  assert.equal(parseBlogListingLayout('feature'), 'grid');
  assert.equal(parseBlogListingLayout(['sidebar-left']), 'grid');
  assert.equal(parseBlogArticleLayout('feature'), 'feature');
  assert.equal(parseBlogArticleLayout('compact'), 'sidebar');
});

test('layout links retain encoded filters and independent pagination state', () => {
  assert.equal(
    blogLayoutHref('/ru/press', { q: 'новости & Rust', page: 2, layout: 'compact' }),
    '/ru/press?q=%D0%BD%D0%BE%D0%B2%D0%BE%D1%81%D1%82%D0%B8+%26+Rust&page=2&layout=compact',
  );
  assert.equal(
    blogLayoutHref('/en/blog/post', { layout: 'feature', commentsPage: 3 }),
    '/en/blog/post?layout=feature&commentsPage=3',
  );
  assert.equal(blogLayoutHref('/en/blog', { layout: undefined, q: '' }), '/en/blog');
});

test('clearing the last listing parameter stays in the localized archive', () => {
  assert.equal(
    blogArchiveHref('/ru/stati', { category: undefined, tag: undefined, layout: undefined, after: null }),
    '/ru/stati?view=archive',
  );
  assert.equal(
    blogArchiveHref('/ru/stati', { q: 'rust & web', page: 2, layout: 'compact' }),
    '/ru/stati?view=archive&q=rust+%26+web&page=2&layout=compact',
  );
});

test('category links on editorial cards preserve the localized archive', () => {
  assert.equal(
    blogCategoryArchiveHref('/ru/stati', '00000000-0000-4000-8000-000000000003'),
    '/ru/stati?view=archive&category=00000000-0000-4000-8000-000000000003',
  );
});

test('editorial search validates a configured UUID without broadening an invalid scope', () => {
  assert.equal(blogSearchCategoryScope(undefined), undefined);
  assert.equal(blogSearchCategoryScope("00000000-0000-4000-8000-0000000000AB"), "00000000-0000-4000-8000-0000000000ab");
  for (const invalid of ["", "wrong", "000000000000400080000000000000ab"]) {
    assert.equal(blogSearchCategoryScope(invalid), null);
  }
});

test('editorial archive keeps only the confirmed category and the localized route', () => {
  const feed = { featured: { categoryId: 'featured' }, latest: [{ categoryId: 'latest' }] };
  assert.equal(
    blogEditorialCategoryHref('/ru/stati', 'latest', feed),
    '/ru/stati?view=archive&category=latest',
  );
  assert.equal(
    blogEditorialCategoryHref('/ru/stati', 'featured', { ...feed, latest: [] }),
    '/ru/stati?view=archive&category=featured',
  );
  assert.equal(blogEditorialCategoryHref('/ru/stati', 'missing', feed), null);
  assert.equal(blogEditorialCategoryHref('/ru/stati', 'latest', null), null);
  assert.equal(blogEditorialCategoryHref('/ru/stati', null, feed), null);
});


test('latest collection archive keeps the exact tag and category on the localized route', () => {
  const feed = { featured: { categoryId: 'featured' }, latest: [{ categoryId: 'recent' }] };
  assert.deepEqual(blogEditorialLatestArchive('/ru/stati', null, 'rust & web', feed), {
    href: '/ru/stati?view=archive&tag=rust+%26+web',
    kind: 'collection',
  });
  assert.deepEqual(blogEditorialLatestArchive('/ru/stati', 'recent', 'rust & web', feed), {
    href: '/ru/stati?view=archive&category=recent&tag=rust+%26+web',
    kind: 'collection',
  });
  assert.equal(blogEditorialLatestArchive('/ru/stati', 'featured', 'rust', feed), null);
  assert.equal(blogEditorialLatestArchive('/ru/stati', null, 'rust', { ...feed, latest: [] }), null);
  assert.equal(blogEditorialLatestArchive('/ru/stati', null, 'rust', null), null);
  assert.deepEqual(blogEditorialLatestArchive('/ru/stati', 'featured', undefined, feed), {
    href: '/ru/stati?view=archive&category=featured',
    kind: 'category',
  });
});
