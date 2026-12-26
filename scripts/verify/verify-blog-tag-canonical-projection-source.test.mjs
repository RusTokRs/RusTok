#!/usr/bin/env node

import test from 'node:test';
import assert from 'node:assert/strict';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const repositoryRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const verifier = path.join(repositoryRoot, 'scripts/verify/verify-blog-tag-canonical-projection-source.mjs');
const files = [
  'crates/modules/rustok-blog/contracts/evidence/blog-tag-canonical-projection-source.json',
  'crates/modules/rustok-blog/src/services/tag.rs',
  'crates/modules/rustok-blog/src/services/tag/relations.rs',
  'crates/modules/rustok-taxonomy/src/services.rs',
  'crates/modules/rustok-taxonomy/src/owner_read.rs',
  'crates/modules/rustok-taxonomy/src/translation_target_tests.rs',
  'crates/modules/rustok-blog/tests/taxonomy_tags.rs',
  'crates/modules/rustok-blog/src/services/search_projection.rs',
  'crates/modules/rustok-search/tests/blog_projection_postgres_test.rs',
  'crates/modules/rustok-search/contracts/evidence/search-blog-projection-postgres-harness.json',
  'crates/modules/rustok-blog/contracts/evidence/history/implementation-plan-slice-103.md',
  'crates/modules/rustok-blog/docs/architecture.md',
  'crates/modules/rustok-taxonomy/docs/README.md',
  'crates/modules/rustok-forum/src/search_projection.rs',
];
function absolute(root, relativePath) { return path.join(root, relativePath); }
function write(root, relativePath, content) {
  const target = absolute(root, relativePath);
  mkdirSync(path.dirname(target), { recursive: true });
  writeFileSync(target, content);
}
function fixture(mutator = () => {}) {
  const root = mkdtempSync(path.join(tmpdir(), 'rustok-blog-tag-source-'));
  for (const relativePath of files) {
    const target = absolute(root, relativePath);
    mkdirSync(path.dirname(target), { recursive: true });
    cpSync(path.join(repositoryRoot, relativePath), target);
  }
  mutator(root);
  return root;
}
function run(root) {
  return spawnSync(process.execPath, [verifier], {
    cwd: repositoryRoot,
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: 'utf8',
  });
}
function rejects(mutator) {
  const root = fixture(mutator);
  try { return run(root); }
  finally { rmSync(root, { recursive: true, force: true }); }
}

test('accepts canonical Blog tag read/Search source', () => {
  const root = fixture();
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.match(result.stdout, /source=blog_post_tags\+taxonomy/);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('rejects metadata resurrection on empty relation set', () => {
  const result = rejects((root) => {
    const file = 'crates/modules/rustok-blog/src/services/tag/relations.rs';
    const source = readFileSync(absolute(root, file), 'utf8');
    write(root, file, source.replace('return Ok(tags_by_post);', 'return Ok(HashMap::new());'));
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /tags_by_post/);
});

test('rejects removal of the Blog read regression harness', () => {
  const result = rejects((root) => {
    const file = 'crates/modules/rustok-blog/tests/taxonomy_tags.rs';
    const source = readFileSync(absolute(root, file), 'utf8');
    write(root, file, source.replace('post_read_does_not_resurrect_metadata_tags_after_relations_are_removed', 'removed_read_case'));
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /post_read_does_not_resurrect/);
});

test('rejects metadata-backed Search projection', () => {
  const result = rejects((root) => {
    const file = 'crates/modules/rustok-blog/src/services/search_projection.rs';
    const source = readFileSync(absolute(root, file), 'utf8');
    const mutated = source.replace(
      'let tag_map = load_post_tags_map(',
      "let tag_map = load_metadata_tags(p.metadata -> 'tags', ",
    );
    assert.notEqual(mutated, source, 'the mutation must replace the live tag loader call');
    write(root, file, mutated);
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /forbidden|p\.metadata -> 'tags'/);
});

test('rejects a Search-side writer inside the Blog owner source', () => {
  const result = rejects((root) => {
    const file = 'crates/modules/rustok-blog/src/services/search_projection.rs';
    const source = readFileSync(absolute(root, file), 'utf8');
    write(root, file, `${source}\n// FROM search_documents WHERE document_key = $1\n`);
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /forbidden FROM search_documents/);
});

test('rejects removal of global Taxonomy Tag Search invalidation proof', () => {
  const result = rejects((root) => {
    const file = 'crates/modules/rustok-blog/contracts/evidence/blog-tag-canonical-projection-source.json';
    const value = JSON.parse(readFileSync(absolute(root, file), 'utf8'));
    value.source_contract.global_tag_search_invalidation_implemented = false;
    write(root, file, `${JSON.stringify(value, null, 2)}\n`);
  });
  assert.notEqual(result.status, 0);
  assert.ok(result.stderr.includes('source/execution drift'));
});
