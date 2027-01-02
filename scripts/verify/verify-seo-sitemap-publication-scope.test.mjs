import assert from 'node:assert/strict';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const contract = 'crates/libs/rustok-seo-targets/src/lib.rs';
const forum = 'crates/modules/rustok-forum/src/seo_audience_targets.rs';
const product = 'crates/modules/rustok-product/src/seo_targets.rs';
const files = [
  contract, forum, product,
  'crates/modules/rustok-blog/src/integrations/seo_targets.rs',
  'crates/modules/rustok-pages/src/seo_targets.rs',
  'crates/modules/rustok-taxonomy/src/seo_targets.rs',
  'crates/modules/rustok-seo/src/services/sitemaps.rs',
  'crates/modules/rustok-seo/src/services/bulk.rs',
  'crates/modules/rustok-seo/src/services/diagnostics.rs',
];

function mutate(file, before, after, expected) {
  const root = mkdtempSync(path.join(tmpdir(), 'seo-sitemap-scope-'));
  try {
    for (const relative of files) {
      const target = path.join(root, relative);
      mkdirSync(path.dirname(target), { recursive: true });
      copyFileSync(path.join(repo, relative), target);
    }
    const run = () => spawnSync(process.execPath,
      [path.join(repo, 'scripts/verify/verify-seo-sitemap-publication-scope.mjs')],
      { cwd: root, encoding: 'utf8' });
    const baseline = run();
    assert.equal(baseline.status, 0, baseline.stderr);
    const target = path.join(root, file);
    const original = readFileSync(target, 'utf8');
    assert.ok(original.includes(before), `mutation must apply: ${before}`);
    writeFileSync(target, original.replace(before, after));
    const result = run();
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, expected);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('selected sitemap must compare the whole runtime publication proof', () => {
  mutate(contract, 'expected.channel_scope() == actual.channel_scope()', 'true', /selected sitemap materialization/);
});
test('sitemap owner batch must cover exact requested identities', () => {
  mutate(contract, 'if &seen != expected', 'if false', /selected sitemap materialization/);
});
test('fallback content must not become a canonical sitemap URI', () => {
  mutate(contract, 'record.effective_locale != locale', 'false', /selected sitemap materialization/);
});
test('both Forum registered providers must select the scoped candidate owner', () => {
  mutate(forum, 'selected_forum_sitemap(self, runtime, request, true)', 'topic_provider().sitemap_candidates(runtime, request)', /both registered Forum sitemap providers/);
});
test('Product selected enumeration must use the public target owner batch', () => {
  mutate(product, '.materialize_selected(self, runtime, &product_ids)', '.materialize_unscoped(self, runtime, &product_ids)', /missing request.materialize_selected/);
});
