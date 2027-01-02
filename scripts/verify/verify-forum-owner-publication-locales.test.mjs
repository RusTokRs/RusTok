import assert from 'node:assert/strict';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const forum = 'crates/modules/rustok-forum';
const files = [
  ...['categories', 'category_tree', 'topics', 'replies', 'read_state',
    'content_commands', 'quote_commands', 'moderation', 'topic_redirect', 'quote_content']
    .map((file) => `src/controllers/${file}.rs`),
  ...['query_runtime', 'category_tree_query', 'reply_audience_query', 'read_state',
    'content_commands', 'quote_commands', 'mutation', 'storefront_read_state', 'quote_query']
    .map((file) => `src/graphql/${file}.rs`),
  'src/services/quote_content_read.rs',
  'src/services/member_card.rs',
  'src/graphql/member_card_query.rs',
  'storefront/src/transport/native_server_adapter_pages.rs',
  'storefront/src/transport/native_server_adapter.rs',
];
function mutate(relative, before, after, expected) {
  const root = mkdtempSync(path.join(tmpdir(), 'forum-owner-publication-'));
  try {
    for (const file of files) {
      const target = path.join(root, forum, file);
      mkdirSync(path.dirname(target), { recursive: true });
      cpSync(path.join(repo, forum, file), target);
    }
    const run = () => spawnSync(process.execPath,
      [path.join(repo, 'scripts/verify/verify-forum-owner-publication-locales.mjs')],
      { cwd: root, encoding: 'utf8' });
    const baseline = run();
    assert.equal(baseline.status, 0, baseline.stderr);
    const target = path.join(root, forum, relative);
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

test('independent REST cannot import Tenant language fallback', () => {
  mutate('src/controllers/topics.rs', 'Some(rustok_api::PLATFORM_FALLBACK_LOCALE)',
    'Some(binding.default_locale.as_str())', /independent owner may not use Tenant language/);
});
test('independent GraphQL cannot extract Tenant language fallback', () => {
  mutate('src/graphql/query_runtime.rs', 'let (storage, _) =',
    'let (storage, default_locale) =', /owner context cannot extract Tenant language/);
});
test('public historical quote cannot omit host Channel proof', () => {
  mutate('src/controllers/quote_content.rs', 'ForumPublicationLocale::admit(',
    'ForumPublicationLocale::unchecked(', /get_public_quote_content Channel proof/);
});
test('historical quote read cannot ignore exact selected locale', () => {
  mutate('src/services/quote_content_read.rs',
    'policy.matches_publication(tenant_id, slug, &locale)',
    'policy.matches_publication(tenant_id, slug, "en")', /exact quote publication locale/);
});

test('member card must consume selected presentation default', () => {
  mutate('src/services/member_card.rs', 'Some(publication.default_locale())',
    'Some("en")', /member card selected Profiles scope/);
});
test('native topic continuation cannot drop the selected owner binding', () => {
  mutate('storefront/src/transport/native_server_adapter_pages.rs',
    '.with_list_publication(publication.policy())', '',
    /native topic continuation must bind both selected owners/);
});
