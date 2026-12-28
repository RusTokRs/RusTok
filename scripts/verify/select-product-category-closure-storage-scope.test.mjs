import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { ledgerPath, productPaths, selectRehearsal } from "./select-product-category-closure-storage-scope.mjs";

const cat34 = { id: "product-category-closure-storage-retirement", migration: "m20260829_000020_retire_product_category_closure_storage", owner: "rustok-product", mode: "none", reason: "unchanged" };
const ledger = (...entries) => JSON.stringify({ contracts: entries });
const unexpected = () => { throw new Error("unexpected ledger read"); };

test("unrelated migration entry and other module files do not select Product runtime", () => {
  assert.equal(selectRehearsal([ledgerPath, "crates/modules/rustok-modules/src/migrations/new.rs"],
    () => ledger(cat34), () => ledger(cat34, { id: "other", migration: "other", mode: "none" })), false);
  assert.equal(selectRehearsal(["xtask/docs/implementation-plan.md"], unexpected, unexpected), false);
});
test("actual CAT-34 entry change, removal or introduction selects rehearsal", () => {
  for (const [a,b] of [[ledger(cat34), ledger({ ...cat34, reason: "changed" })],
    [ledger(cat34), ledger()], [ledger(), ledger(cat34)]]) {
    assert.equal(selectRehearsal([ledgerPath], () => a, () => b), true);
  }
});
test("mixed PR containing actual Product change is allowed and tested, not rejected", () => {
  for (const file of productPaths) {
    assert.equal(selectRehearsal([file, "crates/modules/rustok-modules/src/new.rs"], unexpected, unexpected), true);
  }
});
test("ambiguous or malformed shared ledger fails closed", () => {
  assert.throws(() => selectRehearsal([ledgerPath], () => ledger(cat34, cat34), () => ledger(cat34)), /ambiguous/);
  assert.throws(() => selectRehearsal([ledgerPath], () => "{}", () => ledger(cat34)), /invalid/);
});
test("workflow triggers and selector cover the same inputs, gate only expensive job", () => {
  const workflow = readFileSync(".github/workflows/product-category-closure-storage-retirement.yml", "utf8");
  for (const file of [...productPaths, ledgerPath]) assert.ok(workflow.includes(`      - "${file}"`), file);
  assert.match(workflow, /run: node scripts\/verify\/verify-product-category-closure-storage-retirement\.mjs/);
  assert.match(workflow, /needs: scope\n    if: needs\.scope\.outputs\.rehearse == 'true'/);
  assert.doesNotMatch(workflow, /Assert bounded CAT-34 file set/);
  assert.match(workflow, /needs: \[scope, closure-storage-retirement-postgres\]/);
  assert.match(workflow, /test "\$SOURCE_RESULT" = success/);
  assert.match(workflow, /true\) test "\$POSTGRES_RESULT" = success/);
  assert.match(workflow, /false\) test "\$POSTGRES_RESULT" = skipped/);
  assert.match(workflow, /git fetch --no-tags --depth=1 origin "\$BASE_SHA"\n *git diff --check/);
});
