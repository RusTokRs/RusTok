import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const script = fileURLToPath(new URL("./verify-blog-category-hierarchy-command.mjs", import.meta.url));
const root = path.resolve(path.dirname(script), "../..");
const blog = "crates/modules/rustok-blog/";
const createPath = blog + "src/services/category/commands/copy.rs";
const controllerPath = blog + "src/controllers/categories.rs";
const schema = blog + "src/migrations/m20261029_000001_create_blog_schema/schema/";
const paths = [
  blog + "src/dto/category.rs", blog + "src/dto/category_command.rs",
  createPath, blog + "src/services/category/commands/placement.rs",
  blog + "src/services/category/commands/delete.rs", blog + "src/services/category/owner.rs",
  blog + "src/error/mod.rs", "crates/modules/rustok-content-orchestration/src/blog_taxonomy.rs",
  blog + "src/entities/blog_category.rs", schema + "tables/categories.rs",
  schema + "postgres.rs", schema + "sqlite.rs", blog + "src/domain/mod.rs",
  blog + "src/migrations/mod.rs", controllerPath, blog + "src/controllers/mod.rs",
  blog + "src/controllers/openapi.rs", blog + "tests/category_hierarchy.rs",
  blog + "tests/category_taxonomy_delete_lifecycle.rs",
  blog + "tests/category_taxonomy_mutation_response_cutover.rs",
  blog + "docs/category-hierarchy-contract.md",
];
const run = (dir) => spawnSync(process.execPath, [script], {
  env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: dir }, encoding: "utf8",
});
function mutate(relative, transform, message) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "blog-category-hierarchy-"));
  try {
    for (const relative of paths) {
      const target = path.join(dir, relative);
      fs.mkdirSync(path.dirname(target), { recursive: true });
      fs.copyFileSync(path.join(root, relative), target);
    }
    const target = path.join(dir, relative);
    const current = fs.readFileSync(target, "utf8");
    const broken = transform(current);
    assert.notEqual(broken, current);
    fs.writeFileSync(target, broken);
    const result = run(dir);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, message);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}
test("current bound-table hierarchy contract passes", () => {
  const result = run(root);
  assert.equal(result.status, 0, result.stderr);
});
test("creation lock cannot be masked by the same lock in localized update", () => {
  mutate(createPath, (text) => text.replace(".lock_category_hierarchy_writer_in_tx(&txn, storage)", ".lock_category_hierarchy_writer_in_tx(&txn, other_scope)"), /Blog Category create transaction: missing or unordered/);
});
test("HTTP move must retain the authenticated bound scope", () => {
  mutate(controllerPath, (text) => text.replace(".move_category(binding.scope, id, security_context(&auth), input)", ".move_category(unbound, id, security_context(&auth), input)"), /Blog Category HTTP move bound authority/);
});
