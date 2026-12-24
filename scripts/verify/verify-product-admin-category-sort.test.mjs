#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const scriptPath = path.resolve("scripts/verify/verify-product-admin-category-sort.mjs");

function write(root, relativePath, content) {
  const absolutePath = path.join(root, relativePath);
  mkdirSync(path.dirname(absolutePath), { recursive: true });
  writeFileSync(absolutePath, content);
}


const admin = "crates/modules/rustok-product/admin/src";
const files = [
  `${admin}/catalog_controls.rs`,
  `${admin}/ui/catalog_admin.rs`,
  `${admin}/catalog_transport.rs`,
  `${admin}/transport/admin_catalog_graphql.rs`,
  `${admin}/transport/admin_catalog_native.rs`,
  "crates/modules/rustok-product/ports/src/catalog_query_input.rs",
  "crates/modules/rustok-product/src/services/catalog/admin_queries.rs",
  "crates/modules/rustok-commerce/src/graphql/product_catalog.rs",
  "crates/modules/rustok-product/docs/implementation-plan.md",
];

function fixture(mutation) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-product-admin-category-sort-"));
  for (const file of files) {
    const before = readFileSync(file, "utf8");
    const after = mutation?.file === file ? mutation.change(before) : before;
    if (mutation?.file === file) assert.notEqual(after, before, `mutation must change ${file}`);
    write(root, file, after);
  }
  return root;
}

function run(root) {
  return spawnSync("node", [scriptPath], {
    cwd: path.resolve("."),
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: "utf8",
  });
}

function reject(options, pattern) {
  const root = fixture(options);
  try {
    const result = run(root);
    assert.notEqual(result.status, 0, "expected mutation fixture to fail");
    assert.match(result.stderr, pattern);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("admin category/sort guard passes canonical fixture", () => {
  const root = fixture();
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.match(result.stdout, /product admin category\/sort verification passed/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});


for (const [name, file, before, after, diagnostic] of [
  ["missing UI category",
    `${admin}/ui/catalog_admin.rs`, 'name="category_id"', 'name="wrong_category_id"', /admin UI must retain/],
  ["a facade that drops the supplied controls",
    `${admin}/catalog_transport.rs`, "admin_catalog_native::fetch_products(tenant_id, locale, controls)",
    "admin_catalog_native::fetch_products(tenant_id, locale, ProductAdminListInput::default())", /forward the complete list controls to native/],
  ["a GraphQL filter that drops the sort direction",
    `${admin}/transport/admin_catalog_graphql.rs`, "sort_direction: controls.sort_direction",
    "sort_direction: None", /map sort_direction from the supplied controls/],
  ["swapped native sort arguments",
    `${admin}/transport/admin_catalog_native.rs`, /controls\.sort_by,\s*controls\.sort_direction,/,
    "controls.sort_direction, controls.sort_by,", /owner request's argument order/],
  ["missing owner category execution",
    "crates/modules/rustok-product/src/services/catalog/admin_queries.rs", "PrimaryCategoryId.is_in(subtree)",
    "PrimaryCategoryId.is_not_in(subtree)", /owner execution must retain/],
]) {
  test(`admin category/sort guard rejects ${name}`, () => {
    reject({ file, change: (source) => source.replace(before, after) }, diagnostic);
  });
}
