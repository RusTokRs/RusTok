import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const guard = path.join(root, "scripts/verify/verify-forum-category-taxonomy-browser-evidence.mjs");
const tree = "crates/modules/rustok-forum/src/services/category_taxonomy_tree_read.rs";
const projection = "crates/modules/rustok-forum/src/services/category_taxonomy_read.rs";
const adapter = "crates/modules/rustok-distribution/src/forum_taxonomy_port.rs";
const paths = [
  "apps/next-admin/tests/forum-category-taxonomy/browser-evidence.spec.ts",
  "apps/next-admin/playwright.forum-category-taxonomy.config.ts",
  "crates/modules/rustok-forum/contracts/evidence/forum-category-taxonomy-browser-execution-contract.json",
  ".github/workflows/forum-category-taxonomy-browser-evidence.yml",
  "apps/next-admin/package.json",
  "crates/modules/rustok-forum/admin/src/ui/root.rs",
  "crates/modules/rustok-forum/admin/src/ui/category_dnd.rs",
  "crates/modules/rustok-forum/storefront/src/ui/leptos.rs",
  tree,
  projection,
  "crates/modules/rustok-forum/src/ports/taxonomy.rs",
  adapter,
  "apps/storefront/src/forum_category_route.rs",
];
function verify(mutate = () => {}) {
  const temporary = mkdtempSync(path.join(tmpdir(), "forum-browser-owner-"));
  function write(file, content) {
    const filename = path.join(temporary, file);
    mkdirSync(path.dirname(filename), { recursive: true });
    writeFileSync(filename, content);
  }
  try {
    for (const file of paths) write(file, readFileSync(path.join(root, file), "utf8"));
    mutate({ write, read: file => readFileSync(path.join(temporary, file), "utf8") });
    return spawnSync(process.execPath, [guard], { cwd: temporary, encoding: "utf8" });
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
}
test("browser evidence still recognizes canonical port-backed owner projection", () => {
  const result = verify();
  assert.equal(result.status, 0, result.stderr);
});
test("browser evidence rejects bypassing strict native Taxonomy reads", () => {
  const result = verify(({ write, read }) => {
    write(adapter, read(adapter).replace("TaxonomyOwnerCategoryReader::load_scoped_categories_in_strict", "unbound_projection"));
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /native Taxonomy-backed Forum Category tree projection/);
});
test("browser evidence rejects direct Taxonomy access from Forum tree", () => {
  const result = verify(({ write, read }) => write(tree, read(tree) + "\nuse rustok_taxonomy::entities;"));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Forum Category tree owner port boundary/);
});

test("browser evidence rejects bypassing the shared tree projection", () => {
  const result = verify(({ write, read }) =>
    write(tree, read(tree).replace("taxonomy_read::load_category_projections(", "unbound_projection(")));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Taxonomy-backed Forum Category tree owner/);
});
test("browser evidence rejects dropping the selected locale read boundary", () => {
  const result = verify(({ write, read }) =>
    write(projection, read(projection).replace("port.load_scoped_categories_for_publication(", "unbound_projection(")));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Forum shared Category projection owner/);
});
test("browser evidence rejects direct Taxonomy access from the shared projection", () => {
  const result = verify(({ write, read }) =>
    write(projection, read(projection) + "\nuse rustok_taxonomy::entities;"));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Forum shared Category projection owner port boundary/);
});
