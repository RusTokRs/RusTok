import assert from 'node:assert/strict';
import test from 'node:test';
import { buildBlogPreviewPath } from './preview-link.ts';

test('builds the actual localized storefront preview route', () => {
  assert.equal(
    buildBlogPreviewPath('ru', 'secret-token'),
    '/ru/blog/preview#token=secret-token'
  );
});

test('trims and safely encodes locale and bearer token components', () => {
  assert.equal(
    buildBlogPreviewPath(' en ', 'token/with+reserved?chars'),
    '/en/blog/preview#token=token%2Fwith%2Breserved%3Fchars'
  );
});

test('rejects missing locale or token instead of producing a broken link', () => {
  assert.throws(() => buildBlogPreviewPath(' ', 'secret'));
  assert.throws(() => buildBlogPreviewPath('en', ' '));
});
