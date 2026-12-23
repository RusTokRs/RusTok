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

test('topic thumbnails use the admitted owner URL on both feed variants and hide failed images', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  const feed = readFileSync(new URL('./topic-feed.tsx', import.meta.url), 'utf8');
  for (const name of ['STOREFRONT_TOPICS_QUERY', 'STOREFRONT_UNREAD_TOPICS_QUERY']) {
    const query = api.match(new RegExp('const ' + name + ' = `([^`]+)`;'))?.[1];
    assert.ok(query);
    assert.match(query, /\bcoverUrl\b/);
  }
  assert.match(feed, /topic\.coverUrl && <TopicCoverThumbnail/);
  assert.match(feed, /onError=\{\(\) => setFailed\(true\)\}/);
  assert.match(feed, /<AuthorBadge authorId=\{topic\.authorId\}/);
});

test('topic cover editor uses explicit clear and owner revision tokens', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const editor = readFileSync(new URL('./topic-cover-editor.tsx', import.meta.url), 'utf8');
  assert.match(api, /expectedSourceRevision: snapshot\.sourceRevision/);
  assert.match(api, /expectedRelationRevision: snapshot\.relationRevision/);
  assert.match(detail, /token && topic\.canManageCover && <TopicCoverEditor key=\{contentKey\}/);
  assert.match(editor, /selected \|\| null/);
  assert.match(editor, /auth\.isCurrent\(\)/);
});

test('full discussion and preview show the admitted cover and update it only after a receipt', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  const detail = readFileSync(new URL('./topic-detail-view.tsx', import.meta.url), 'utf8');
  const preview = readFileSync(new URL('./thread-panel.tsx', import.meta.url), 'utf8');
  const editor = readFileSync(new URL('./topic-cover-editor.tsx', import.meta.url), 'utf8');
  assert.match(api, /canManageCover coverUrl/);
  assert.match(api, /mediaId coverUrl sourceRevision relationRevision/);
  assert.match(detail, /<ForumTopicCoverBanner url=\{coverOverride\?\.key === contentKey/);
  assert.match(preview, /<ForumTopicCoverBanner url=\{topic\.coverUrl\}/);
  assert.match(editor, /onCoverChange\(cover\.coverUrl \?\? null\)/);
});
