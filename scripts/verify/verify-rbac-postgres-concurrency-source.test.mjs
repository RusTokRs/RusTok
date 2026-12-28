import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const script = fileURLToPath(new URL("./verify-rbac-postgres-concurrency-source.mjs", import.meta.url));
const root = path.resolve(path.dirname(script), "../..");
const fixturePath = "crates/utils/rustok-test-utils/src/postgres_fixture.rs";
const paths = [
  "apps/server/tests/rbac_postgres_concurrency.rs",
  "apps/server/src/services/rbac_committed_mutations.rs",
  "crates/modules/rustok-rbac/src/role_mutation.rs",
  "crates/modules/rustok-rbac/src/invalidation_generation.rs",
  "crates/modules/rustok-rbac/src/m20261127_000207_couple_static_relation_generation.rs",
  "crates/utils/rustok-test-utils/src/db.rs", fixturePath,
  "crates/modules/rustok-rbac/contracts/evidence/rbac-postgres-concurrency-source.json",
  "crates/modules/rustok-rbac/docs/postgres-concurrency-evidence.md",
  "crates/modules/rustok-rbac/docs/implementation-plan.md",
  "docs/verification/PLATFORM_VERIFICATION_PLAN.md",
];
const run = (dir) => spawnSync(process.execPath, [script], {
  env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: dir }, encoding: "utf8",
});

test("current RBAC fixture contract passes, removing bounded CREATE fails", () => {
  const checked = run(root);
  assert.equal(checked.status, 0, checked.stderr);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rbac-concurrency-source-"));
  try {
    for (const relative of paths) {
      const target = path.join(dir, relative);
      fs.mkdirSync(path.dirname(target), { recursive: true });
      fs.copyFileSync(path.join(root, relative), target);
    }
    const target = path.join(dir, fixturePath);
    const current = fs.readFileSync(target, "utf8");
    const broken = current.replace(/match tokio::time::timeout\(\s*CREATE_TIMEOUT,\s*create_postgres_database_with_template\(&admin, &name, template0\),\s*\).await/, "match create_postgres_database_with_template(&admin, &name, template0).await");
    assert.notEqual(broken, current);
    fs.writeFileSync(target, broken);
    const result = run(dir);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /database CREATE must be bounded/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
