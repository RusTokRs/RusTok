import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

test('forum avatars use an owner-confirmed URL, not a media ID or a guessed endpoint', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  const badge = readFileSync(new URL('./member-card.tsx', import.meta.url), 'utf8');
  assert.match(api, /forumMemberCards\([^)]*\) \{\s*userId avatarUrl/);
  assert.match(badge, /url=\{card\.avatarUrl\}/);
  assert.match(badge, /url && !failed/);
  assert.match(badge, /onError=\{\(\) => setFailed\(true\)\}/);
  assert.match(badge, /rounded-full/);
  assert.doesNotMatch(badge, /avatarMediaId/);
});
