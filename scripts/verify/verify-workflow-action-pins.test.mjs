import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const verifier = fileURLToPath(new URL("./verify-workflow-action-pins.mjs", import.meta.url));
const sha = "a".repeat(40);

function check(reference, inputs = "") {
  const root = mkdtempSync(join(tmpdir(), "workflow-pins-"));
  try {
    const workflows = join(root, ".github", "workflows");
    mkdirSync(workflows, { recursive: true });
    writeFileSync(
      join(workflows, "sample.yml"),
      `jobs:\n  check:\n    steps:\n      - uses: ${reference}\n${inputs}`,
    );
    const result = spawnSync(process.execPath, [verifier], { cwd: root, encoding: "utf8" });
    assert.ifError(result.error);
    return result;
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("accepts immutable root actions and CodeQL action subdirectories", () => {
  for (const ref of [
    `actions/checkout@${sha}`,
    `github/codeql-action/init@${sha}`,
    `github/codeql-action/analyze@${sha}`,
    `owner/repo/.github/workflows/check.yml@${sha}`,
  ]) {
    const result = check(ref);
    assert.equal(result.status, 0, result.stderr);
  }
});

test("rejects movable refs and traversing action subpaths", () => {
  for (const ref of [
    "github/codeql-action/init@v4",
    "actions/checkout@main",
    `owner/repo/../init@${sha}`,
    `owner/repo/./init@${sha}`,
  ]) {
    const result = check(ref);
    assert.equal(result.status, 1, result.stdout);
    assert.match(result.stderr, /mutable or malformed/);
  }
});

test("continues requiring explicit Rust toolchain on immutable action", () => {
  const ref = `dtolnay/rust-toolchain@${sha}`;
  const missing = check(ref);
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /explicit toolchain/);
  const declared = check(ref, "        with:\n          toolchain: 1.100.1\n");
  assert.equal(declared.status, 0, declared.stderr);
});
