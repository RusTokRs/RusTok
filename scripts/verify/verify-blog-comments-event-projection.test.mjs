#!/usr/bin/env node

import test from 'node:test';
import assert from 'node:assert/strict';
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

const verifier = path.resolve('scripts/verify/verify-blog-comments-event-projection.mjs');
const files = [
  'crates/modules/rustok-blog/contracts/evidence/blog-comments-event-projection.json',
  'crates/modules/rustok-blog/contracts/blog-fba-registry.json',
  'crates/modules/rustok-blog/src/services/comment_projection.rs',
  'crates/modules/rustok-blog/src/services/comment_projection/tests.rs',
  'crates/modules/rustok-blog/src/services/mod.rs',
  'crates/modules/rustok-blog/src/entities/blog_post.rs',
  'crates/modules/rustok-blog/src/services/comment.rs',
  'crates/modules/rustok-blog/src/migrations/m20261208_000001_add_blog_comment_projection_revision.rs',
  'crates/modules/rustok-blog/src/entities/blog_comment_projection_delivery.rs',
  'crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema.rs',
  'crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema/schema/tables/comment_projection_deliveries.rs',
  'crates/modules/rustok-blog/src/module.rs',
  'crates/modules/rustok-blog/tests/comment_projection_postgres_test.rs',
  'crates/modules/rustok-blog/tests/comment_projection_restart_postgres_test.rs',
  'crates/modules/rustok-blog/tests/comment_projection_duplicate_race_postgres_test.rs',
  'crates/modules/rustok-blog/tests/comment_projection_dispatcher_duplicate_postgres_test.rs',
  'crates/modules/rustok-blog/src/integrations/public_comments_snapshot.rs',
  'crates/modules/rustok-blog/docs/implementation-plan.md',
];

function copy(root, relativePath) {
  const target = path.join(root, relativePath);
  mkdirSync(path.dirname(target), { recursive: true });
  writeFileSync(target, readFileSync(relativePath));
}

function mutate(root, relativePath, transform) {
  const target = path.join(root, relativePath);
  writeFileSync(target, transform(readFileSync(target, 'utf8')));
}

function mutateJson(root, relativePath, transform) {
  mutate(root, relativePath, (source) => {
    const value = JSON.parse(source);
    transform(value);
    return JSON.stringify(value, null, 2);
  });
}

function fixture(mutator) {
  const root = mkdtempSync(path.join(tmpdir(), 'rustok-blog-comment-projection-'));
  files.forEach((file) => copy(root, file));
  mutator?.(root);
  return root;
}

function run(root) {
  return spawnSync(process.execPath, [verifier], {
    cwd: path.resolve('.'),
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: 'utf8',
  });
}

function cleanup(root) {
  assert.equal(path.dirname(path.resolve(root)), path.resolve(tmpdir()));
  assert.match(path.basename(root), /^rustok-blog-comment-projection-/);
  rmSync(root, { recursive: true, force: true });
}

function rejects(mutator) {
  const root = fixture(mutator);
  try {
    return run(root);
  } finally {
    cleanup(root);
  }
}

test('accepts the authoritative Comments-owned projection contract', () => {
  const root = fixture();
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
  } finally {
    cleanup(root);
  }
});

test('rejects projection tests that still exist but are not attached to the module', () => {
  const result = rejects((root) => mutate(
    root,
    'crates/modules/rustok-blog/src/services/comment_projection.rs',
    (source) => source.replace('#[cfg(test)]\nmod tests;', ''),
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /missing #\[cfg\(test\)\]/);
});

test('rejects a projection that stops reading the Comments owner total', () => {
  const result = rejects((root) => mutate(
    root,
    'crates/modules/rustok-blog/src/services/comment_projection.rs',
    (source) => source.replace('.list_public_comments_for_target(', '.list_comments_for_target('),
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /list_public_comments_for_target/);
});

test('rejects removal of the post row lock and optimistic revision fence', () => {
  const result = rejects((root) => mutate(
    root,
    'crates/modules/rustok-blog/src/services/comment_projection.rs',
    (source) => source.replaceAll('.lock_exclusive()', '.lock_shared()'),
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /lock_exclusive/);
});

test('rejects reintroduction of event-id causal ordering', () => {
  const result = rejects((root) => mutate(
    root,
    'crates/modules/rustok-blog/src/services/comment_projection.rs',
    (source) => source + '\n// delivery.event_id >= envelope.id\n',
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /forbidden stale marker/);
});

test('rejects a projection that stops publishing the neutral reindex event', () => {
  const result = rejects((root) => mutate(
    root,
    'crates/modules/rustok-blog/src/services/comment_projection.rs',
    (source) => source.replaceAll('DomainEvent::ReindexRequested', 'DomainEvent::Other'),
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /DomainEvent::ReindexRequested/);
});

test('rejects removal of the persisted per-post projection revision', () => {
  const result = rejects((root) => mutate(
    root,
    'crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema/schema/tables/comment_projection_deliveries.rs',
    (source) => source.replaceAll('ProjectionRevision', 'ProjectionGeneration'),
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /ProjectionRevision/);
});

test('rejects evidence that claims runtime execution without retained evidence', () => {
  const result = rejects((root) => mutateJson(
    root,
    'crates/modules/rustok-blog/contracts/evidence/blog-comments-event-projection.json',
    (evidence) => { evidence.runtime_status = 'passed'; },
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /execution status must remain unverified/);
});

test('rejects a registry that gives event payloads authority over comment counts', () => {
  const result = rejects((root) => mutateJson(
    root,
    'crates/modules/rustok-blog/contracts/blog-fba-registry.json',
    (registry) => { registry.event_projection.authority = 'event_payload'; },
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /projection authority\/readiness drift/);
});

test('rejects a stale projection case matrix', () => {
  const result = rejects((root) => mutateJson(
    root,
    'crates/modules/rustok-blog/contracts/evidence/blog-comments-event-projection.json',
    (evidence) => { evidence.source_harness.cases = ['projection_delta_tracks_comment_state_not_delivery_order']; },
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /unit case matrix drift/);
});

test('rejects removal of the persisted-count reconciliation gate from the plan', () => {
  const result = rejects((root) => writeFileSync(
    path.join(root, 'crates/modules/rustok-blog/docs/implementation-plan.md'),
    'Projection readiness with no follow-up.',
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /missing comments\.md#repairing-a-count/);
});

test('rejects reconciliation that stops advancing the shared generation', () => {
  const result = rejects((root) => mutate(
    root,
    'crates/modules/rustok-blog/src/services/comment_projection.rs',
    (source) => source.replace(
      /persist_comment_projection_in_tx\(\s*storage,\s*&txn,\s*&current_post,\s*authoritative_count,?\s*\)/,
      'persist_count_without_generation(&txn, &current_post, authoritative_count)',
    ),
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /reconciliation must share the durable generation/);
});

test('rejects a migration that fails to backfill the old receipt frontier', () => {
  const result = rejects((root) => mutate(
    root,
    'crates/modules/rustok-blog/src/migrations/m20261208_000001_add_blog_comment_projection_revision.rs',
    (source) => source.replace('SELECT MAX(delivery.projection_revision)', 'SELECT 0'),
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /missing SELECT MAX/);
});

test('rejects unchecked projection revision arithmetic', () => {
  const result = rejects((root) => mutate(
    root,
    'crates/modules/rustok-blog/src/services/comment_projection.rs',
    (source) => source.replace('.checked_add(1)', '.wrapping_add(1)'),
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /revision must advance with checked_add/);
});

test('rejects publishing a Blog post edit event from the projection', () => {
  const result = rejects((root) => mutate(
    root,
    'crates/modules/rustok-blog/src/services/comment_projection.rs',
    (source) => source.replace('DomainEvent::ReindexRequested', 'DomainEvent::BlogPostUpdated'),
  ));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /forbidden stale marker DomainEvent::BlogPostUpdated/);
});
