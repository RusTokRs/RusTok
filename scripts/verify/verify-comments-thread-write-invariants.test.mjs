#!/usr/bin/env node

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const verifier = path.resolve("scripts/verify/verify-comments-thread-write-invariants.mjs");
const comments = "crates/modules/rustok-comments";
const thread = `${comments}/src/entities/comment_thread.rs`;
const service = `${comments}/src/services.rs`;
const firstThreadTest = `${comments}/tests/thread_creation_concurrency.rs`;
const files = [
  thread,
  service,
  firstThreadTest,
  `${comments}/src/entities/comment.rs`,
  `${comments}/src/entities/comment_thread_identity_lock.rs`,
  `${comments}/src/entities/mod.rs`,
  `${comments}/src/entities/thread_storage_tests.rs`,
  `${comments}/src/migrations/m20260723_000008_repair_comment_thread_counters.rs`,
  `${comments}/src/migrations/m20260723_000009_add_comment_thread_identity_locks.rs`,
  `${comments}/src/migrations/mod.rs`,
  `${comments}/tests/thread_write_invariants.rs`,
  `${comments}/contracts/evidence/comments-thread-write-invariants.json`,
  `${comments}/docs/implementation-plan.md`,
];

function runFixture(mutation) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-comments-thread-invariants-"));
  try {
    for (const file of files) {
      const target = path.join(root, file);
      const source = readFileSync(file, "utf8");
      const content = mutation?.file === file
        ? source.replace(mutation.before, mutation.after ?? "")
        : source;
      if (mutation?.file === file) assert.notEqual(source, content, "fixture must break the selected check");
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, content);
    }
    return spawnSync(process.execPath, [verifier], {
      env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
      encoding: "utf8",
    });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("thread write verifier accepts the owner invariant contract", () => {
  const result = runFixture();
  assert.equal(result.status, 0, result.stderr || result.stdout);
});

for (const [name, mutation, reason] of [
  [
    "rejects a missing identity row lock",
    { file: thread, before: "identity_lock::Entity::update_many()" },
    /identity_lock::Entity::update_many/,
  ],
  [
    "rejects allocation before obtaining the thread lock",
    {
      file: service,
      before: "comment_thread::find_or_create_in_tx(txn, storage",
      after: "look_up_thread_without_lock(txn, storage",
    },
    /find_or_create_in_tx/,
  ],
  [
    "rejects counter recomputation without the live-row predicate",
    { file: thread, before: ".filter(comment::Column::DeletedAt.is_null())" },
    /DeletedAt.is_null/,
  ],
  [
    "rejects a missing scoped lookup after the identity lock",
    { file: thread, before: "lookup.one(txn).await?", after: "unscoped_lookup(txn).await?" },
    /lookup.one/,
  ],
  [
    "rejects missing insert error propagation",
    {
      file: thread,
      before: "storage.insert_on::<Entity>(txn, [thread.clone()]).await?;",
      after: "storage.insert_on::<Entity>(txn, [thread.clone()]).await.ok();",
    },
    /storage.insert_on/,
  ],
  [
    "rejects missing first-thread concurrency harness",
    { file: firstThreadTest, before: "postgres_concurrent_first_comments_share_one_thread" },
    /postgres_concurrent_first_comments_share_one_thread/,
  ],
  [
    "rejects a non-unique position index",
    {
      file: `${comments}/src/migrations/m20260723_000008_repair_comment_thread_counters.rs`,
      before: ".unique()",
    },
    /\.unique\(\)/,
  ],
  [
    "rejects partition columns in business models",
    {
      file: `${comments}/src/entities/comment.rs`,
      before: "pub thread_id: Uuid,",
      after: "pub tenant_id: Uuid,\n    pub thread_id: Uuid,",
    },
    /forbidden pub tenant_id/,
  ],
]) {
  test(name, () => {
    const result = runFixture(mutation);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, reason);
  });
}
