import assert from 'node:assert/strict';
import test from 'node:test';
import { parseCommentsPage, commentsPageNavigation, boundCommentsPage } from './comments-pagination.ts';

test('normalizes public comment page input before GraphQL serialization', () => {
  for (const raw of [undefined, ['2', '3'], '0', '-1', '2junk', '1e3', '1.5', '18446744073709551616']) {
    assert.equal(parseCommentsPage(raw), 1);
  }
  assert.equal(parseCommentsPage(' 3 '), 3);
  assert.equal(parseCommentsPage('18446744073709551615'), 10_000);
  assert.equal(boundCommentsPage(2_147_483_648), 10_000);
  assert.equal(boundCommentsPage(NaN), 1);
});

test('previous recovers from a removed page and next stops at the request limit', () => {
  assert.deepEqual(commentsPageNavigation(9, 21), { page: 9, totalPages: 2, previousPage: 2, nextPage: null });
  assert.deepEqual(commentsPageNavigation(2, 1), { page: 2, totalPages: 1, previousPage: 1, nextPage: null });
  assert.deepEqual(commentsPageNavigation(10_000, 1_000_000), { page: 10_000, totalPages: 10_000, previousPage: 9_999, nextPage: null });
  assert.deepEqual(commentsPageNavigation(1, 21), { page: 1, totalPages: 2, previousPage: null, nextPage: 2 });
  assert.deepEqual(commentsPageNavigation(7, 0), { page: 1, totalPages: 1, previousPage: null, nextPage: null });
});
