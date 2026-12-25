import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const guard = path.join(root, "scripts/verify/verify-forum-taxonomy-category-binding.mjs");
const forum = "crates/modules/rustok-forum/";
const taxonomy = "crates/modules/rustok-taxonomy/";
const distribution = "crates/modules/rustok-distribution/";
const paths = [
  forum + "src/migrations/m20260823_000029_add_forum_taxonomy_category_binding.rs",
  forum + "src/migrations/mod.rs",
  "docs/migrations/backfill-contracts.json",
  forum + "src/entities/mod.rs",
  forum + "src/entities/forum_category.rs",
  ...["category", "category_owner", "category_command", "category_taxonomy_sync", "category_lifecycle", "mod"].map(s => forum + "src/services/" + s + ".rs"),
  forum + "src/ports/taxonomy.rs",
  forum + "src/lib.rs",
  forum + "src/module.rs",
  forum + "rustok-module.toml",
  "modules.toml",
  distribution + "src/forum_taxonomy_port.rs",
  distribution + "tests/forum_moderation_lost_response_postgres.rs",
  taxonomy + "src/owner_category_hierarchy_mutation.rs",
  taxonomy + "src/owner_category_read.rs",
  taxonomy + "src/lib.rs",
];

function run(mutate = () => {}) {
  const temporary = mkdtempSync(path.join(tmpdir(), "forum-category-owner-"));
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

test("current owner and native Taxonomy adapter satisfy the binding guard", () => {
  const result = run();
  assert.equal(result.status, 0, result.stderr);
});
test("binding guard rejects resurrecting retired Forum hierarchy storage", () => {
  const result = run(({ write, read }) => {
    const file = forum + "src/entities/forum_category.rs";
    write(file, read(file) + "\npub parent_id: Option<Uuid>,");
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /retired Forum Category hierarchy column/);
});
test("binding guard rejects resurrecting the retired staged service", () => {
  const result = run(({ write }) => write(forum + "src/services/category_command_owner.rs", ""));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /retired direct-persistence helper must stay absent/);
});
test("binding guard rejects bypass of the native Taxonomy move delegation", () => {
  const result = run(({ write, read }) => {
    const file = distribution + "src/forum_taxonomy_port.rs";
    write(file, read(file).replace("rustok_taxonomy::move_module_category_in_tx(", "unbound_move("));
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /canonical Taxonomy move/);
});
test("binding guard rejects direct Taxonomy persistence in the Forum owner", () => {
  const result = run(({ write, read }) => {
    const file = forum + "src/services/category_command.rs";
    write(file, read(file) + "\nuse rustok_taxonomy::entities;");
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /direct Taxonomy persistence access/);
});
