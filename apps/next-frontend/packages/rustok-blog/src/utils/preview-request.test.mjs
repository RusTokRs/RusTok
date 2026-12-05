import assert from 'node:assert/strict';
import test from 'node:test';
import { PreviewRequestGuard, tokenFromPreviewHash } from './preview-request.ts';

test('reads a preview token only from the URL fragment', () => {
  assert.equal(tokenFromPreviewHash('#token=secret'), 'secret');
  assert.equal(tokenFromPreviewHash('token=secret%2Fpart'), 'secret/part');
  assert.equal(tokenFromPreviewHash(''), null);
  assert.equal(tokenFromPreviewHash('#other=value'), null);
  assert.equal(tokenFromPreviewHash('#token=%20%20'), null);
});

test('deduplicates an in-flight token and lets the newest token win', () => {
  const guard = new PreviewRequestGuard();
  const first = guard.begin('first-token');
  assert.equal(typeof first, 'number');
  assert.equal(guard.begin(' first-token '), null);

  const second = guard.begin('second-token');
  assert.equal(typeof second, 'number');
  assert.notEqual(second, first);
  assert.equal(guard.isCurrent(first), false);
  assert.equal(guard.isCurrent(second), true);

  const sameTokenInAnotherLocale = guard.begin('tenant-a|ru|second-token');
  assert.equal(typeof sameTokenInAnotherLocale, 'number');
  assert.equal(guard.isCurrent(second), false);
  assert.equal(guard.isCurrent(sameTokenInAnotherLocale), true);

  guard.complete(first);
  assert.equal(guard.isCurrent(sameTokenInAnotherLocale), true);
  guard.complete(second);
  assert.equal(guard.isCurrent(sameTokenInAnotherLocale), true);
  guard.complete(sameTokenInAnotherLocale);
  assert.equal(guard.begin('tenant-a|ru|second-token') !== null, true);
});

test('clearing the fragment invalidates any late response', () => {
  const guard = new PreviewRequestGuard();
  const request = guard.begin('secret');
  assert.equal(typeof request, 'number');
  guard.invalidate();
  assert.equal(guard.isCurrent(request), false);
  assert.equal(guard.begin('secret') !== null, true);
});
