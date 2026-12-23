import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

test('category presentation saves both explicit slots and the baseline revision separately from content', () => {
  const api = readFileSync(new URL('../api/forum.ts', import.meta.url), 'utf8');
  const visual = readFileSync(new URL('./category-visual-editor.tsx', import.meta.url), 'utf8');
  const editor = readFileSync(new URL('./category-editor-dialog.tsx', import.meta.url), 'utf8');
  assert.match(api, /expectedRevision: baseline\.revision, imageMediaId, coverMediaId/);
  assert.match(visual, /saveForumCategoryVisuals\(categoryId, current, image, cover, opts\)/);
  assert.match(visual, /current\.canChoose && renderImagePicker/);
  assert.match(visual, /notice === 'error'/);
  assert.match(editor, /<CategoryVisualEditor key=\{initialCategory\.id\}/);
});
