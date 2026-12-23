import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

test('categories and children display admitted images and optional covers with fallbacks', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  const overview = readFileSync(new URL('./category-overview.tsx', import.meta.url), 'utf8');
  const section = readFileSync(new URL('./forum-section.tsx', import.meta.url), 'utf8');
  const media = readFileSync(new URL('./category-media.tsx', import.meta.url), 'utf8');
  assert.match(api, /icon color imageUrl coverUrl parentId/);
  assert.match(overview, /url=\{category\.imageUrl\}/);
  assert.match(overview, /url=\{category\.coverUrl\}/);
  assert.match(overview, /url=\{sub\.imageUrl\}/);
  assert.match(section, /url=\{child\.imageUrl\}/);
  assert.match(media, /fallback/);
  assert.match(media, /onError=\{\(\) => setFailed\(true\)\}/);
  assert.doesNotMatch(media, /mediaId|\/api\/media/);
});
