import assert from 'node:assert/strict';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const forum = 'crates/modules/rustok-forum';
const owner = `${forum}/src/services/reply.rs`;
const nativePage = `${forum}/storefront/src/transport/native_server_adapter_pages.rs`;
const files = [
  owner,
  `${forum}/src/dto/reply.rs`,
  nativePage,
  `${forum}/src/services/topic_audience_visibility.rs`,
  `${forum}/src/services/reply_audience_read.rs`,
  `${forum}/src/reply_read_transport.rs`,
  `${forum}/src/controllers/replies.rs`,
  `${forum}/src/graphql/reply_audience_query.rs`,
  `${forum}/src/graphql/query_runtime.rs`,
  `${forum}/src/graphql/runtime_data.rs`,
  `${forum}/storefront/src/transport/native_server_adapter.rs`,
  `${forum}/storefront/src/transport/mod.rs`,
  `${forum}/contracts/forum-reply-audience-read.json`,
  `${forum}/contracts/forum-reply-legacy-cutover.json`,
];

function verifyMutation(file, before, after, expected) {
  const root = mkdtempSync(path.join(tmpdir(), 'forum-reply-publication-'));
  try {
    for (const relative of files) {
      const target = path.join(root, relative);
      mkdirSync(path.dirname(target), { recursive: true });
      copyFileSync(path.join(repo, relative), target);
    }
    const run = () => spawnSync(process.execPath,
      [path.join(repo, 'scripts/verify/verify-forum-reply-audience-read.mjs')],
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

test('reply publication requires the exact candidate SQL filter', () => {
  verifyMutation(owner, 'forum_reply::Column::Id.in_subquery(translated)',
    'forum_reply::Column::Id.is_not_null()', /reply selection before keyset paging/);
});

test('reply cursor cannot omit selected Channel revision', () => {
  verifyMutation(owner, 'channel.revision,', '0,', /reply selection before keyset paging/);
});

test('reply response cannot revert to an unrelated body fallback', () => {
  verifyMutation(owner, '.select_exact(locale, &bodies,', '.select_any(locale, &bodies,',
    /exact saved body selection/);
});

test('native continuation must pass the selected proof to Reply owner', () => {
  verifyMutation(nativePage, '.with_publication_locales(publication.policy())', '',
    /storefront_forum_reply_page_native selected reply owner/);
});
