#!/usr/bin/env node

import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

const scriptPath = path.resolve('scripts/verify/verify-blog-ai-richtext-boundary.mjs');

function writeFixtureFile(root, relativePath, content) {
  const target = path.join(root, relativePath);
  mkdirSync(path.dirname(target), { recursive: true });
  writeFileSync(target, content);
}

function fixture(options = {}) {
  const root = mkdtempSync(path.join(tmpdir(), 'rustok-blog-ai-richtext-'));
  const ai = 'crates/modules/rustok-ai';
  const blog = 'crates/modules/rustok-blog';
  const evidence = JSON.parse(readFileSync(path.resolve(
    'crates/modules/rustok-blog/contracts/evidence/blog-ai-richtext-boundary.json',
  ), 'utf8'));
  for (const [key, { path: relativePath, required_markers: markers }] of Object.entries(evidence.sources)) {
    let source = markers.join('\n');
    if (key === 'blog_editorial_port' && options.publishDraft) source = source.replace('publish: false', 'publish: true');
    if (key === 'blog_editorial_port' && options.markdownWriter) source += '\nCONTENT_FORMAT_MARKDOWN';
    if (key === 'blog_writer' && options.noEdit) source = '';
    if (key === 'blog_writer' && options.bypass) source = source.replace('input, true)', 'input, false)');
    if (key === 'blog_guards' && options.noScheduleFence) source = source.replace('blog_post::Column::ScheduledAt.is_null()', '');
    if (key === 'ai_handler' && options.directOwner) source += '\nlet owner = PostService::new(db, events);';
    writeFixtureFile(root, relativePath, source);
  }
  writeFixtureFile(root, evidence.runtime_test, '');
  writeFixtureFile(root, `${ai}/Cargo.toml`, options.directDependency ? 'rustok-blog = {}' : '');
  writeFixtureFile(root, `${blog}/Cargo.toml`, '');
  writeFixtureFile(root, 'crates/modules/rustok-distribution/Cargo.toml', '');
  if (options.obsoleteShim) writeFixtureFile(root, `${ai}/src/rustok_blog.rs`, '');
  writeFixtureFile(
    root,
    'crates/modules/rustok-blog/contracts/evidence/blog-ai-richtext-boundary.json',
    JSON.stringify(evidence),
  );
  writeFixtureFile(
    root,
    'crates/modules/rustok-blog/docs/implementation-plan.md',
    [
      '# plan',
      'AI Blog draft binding',
      'crates/modules/rustok-blog/contracts/evidence/blog-ai-richtext-boundary.json',
      'scripts/verify/verify-blog-ai-richtext-boundary.mjs',
      'scripts/verify/verify-blog-ai-richtext-boundary.test.mjs',
      '35. Bound the AI Blog owner shim.',
    ].join('\n'),
  );
  writeFixtureFile(
    root,
    'crates/modules/rustok-blog/contracts/blog-fba-registry.json',
    JSON.stringify({
      schema_version: 16,
      verification_chain: {
        source_gates: {
          ai_richtext_boundary: {
            package_script: 'verify:blog:ai-richtext-boundary',
            test_package_script: 'test:verify:blog:ai-richtext-boundary',
            verifier: 'scripts/verify/verify-blog-ai-richtext-boundary.mjs',
            self_test: 'scripts/verify/verify-blog-ai-richtext-boundary.test.mjs',
            evidence: 'crates/modules/rustok-blog/contracts/evidence/blog-ai-richtext-boundary.json',
          },
        },
      },
    }),
  );
  writeFixtureFile(
    root,
    'scripts/verify/verify-blog-ai-richtext-boundary.test.mjs',
    'fixture marker',
  );
  writeFixtureFile(
    root,
    'package.json',
    JSON.stringify({
      scripts: {
        'verify:blog:ai-richtext-boundary':
          'node scripts/verify/verify-blog-ai-richtext-boundary.mjs',
        'test:verify:blog:ai-richtext-boundary':
          'node scripts/verify/verify-blog-ai-richtext-boundary.test.mjs',
        'verify:blog:fba':
          'node scripts/verify/verify-blog-fba.mjs && npm run verify:blog:ai-richtext-boundary',
        'test:verify:blog:fba': options.omitTestAggregate
          ? 'node scripts/verify/verify-blog-fba.test.mjs'
          : 'node scripts/verify/verify-blog-fba.test.mjs && npm run test:verify:blog:ai-richtext-boundary',
      },
    }),
  );
  return root;
}

function run(root) {
  return spawnSync(process.execPath, [scriptPath], {
    cwd: root,
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: 'utf8',
  });
}

test('Blog AI richtext verifier accepts the canonical owner-only draft boundary', () => {
  const result = run(fixture());
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /canonical owner-only richtext boundary/);
});

test('Blog AI richtext verifier rejects the obsolete private owner shim', () => {
  const result = run(fixture({ obsoleteShim: true }));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /obsolete AI Blog owner shim/);
});

test('Blog AI richtext verifier rejects a direct owner dependency or call', () => {
  for (const options of [{ directDependency: true }, { directOwner: true }]) {
    const result = run(fixture(options));
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /forbidden rustok-blog|forbidden PostService::new/);
  }
});

test('Blog AI richtext verifier rejects removal of the owner schedule fence', () => {
  const result = run(fixture({ noScheduleFence: true }));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /missing blog_post::Column::ScheduledAt.is_null/);
});

test('Blog AI richtext verifier rejects Markdown-shaped draft writers', () => {
  const result = run(fixture({ markdownWriter: true }));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /forbidden CONTENT_FORMAT_MARKDOWN/);
});

test('Blog AI richtext verifier rejects publish-on-create drift', () => {
  const result = run(fixture({ publishDraft: true }));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /missing publish: false/);
});

test('Blog AI richtext verifier rejects missing aggregate self-test wiring', () => {
  const result = run(fixture({ omitTestAggregate: true }));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /self-test aggregate does not include AI richtext boundary fixture/);
});

test('Blog AI richtext verifier requires the owner entrypoint and draft-only command', () => {
  for (const options of [{ noEdit: true }, { bypass: true }]) {
    const result = run(fixture(options));
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /commands\/editorial\.rs: missing/);
  }
});
