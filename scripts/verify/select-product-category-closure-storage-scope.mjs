// CAT-34 is a persistent Product contract, not a restriction on the rest of
// the PR. Run the source contract on every trigger; select its expensive
// PostgreSQL rehearsal only for actual Product/contract changes.
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { pathToFileURL } from "node:url";

export const ledgerPath = "docs/migrations/backfill-contracts.json";
const migration = "m20260829_000020_retire_product_category_closure_storage";
export const productPaths = new Set([
  `crates/modules/rustok-product/src/migrations/${migration}.rs`,
  "crates/modules/rustok-product/src/migrations/mod.rs",
  "crates/modules/rustok-product/src/migrations/m20260701_000001_create_product_catalog_attributes.rs",
  "crates/modules/rustok-product/src/migrations/m20260701_000002_add_product_catalog_tenant_consistency_constraints.rs",
  "crates/modules/rustok-product/src/services/catalog_schema_service/categories.rs",
  "crates/modules/rustok-product/src/services/catalog_schema_service/effective_forms.rs",
  "crates/modules/rustok-product/docs/category-taxonomy-binding.md",
  "crates/modules/rustok-product/tests/product_category_closure_storage_retirement.rs",
  "scripts/verify/verify-product-category-closure-storage-retirement.mjs",
  "scripts/verify/select-product-category-closure-storage-scope.mjs",
  "scripts/verify/select-product-category-closure-storage-scope.test.mjs",
  ".github/workflows/product-category-closure-storage-retirement.yml",
  ".github/workflows/product-category-closure-invariant-retirement.yml",
]);

function productContract(contents) {
  const register = JSON.parse(contents);
  if (!Array.isArray(register.contracts)) {
    throw new Error("invalid migration backfill register");
  }
  const matching = register.contracts.filter(
    (entry) => entry.migration === migration || entry.id === "product-category-closure-storage-retirement",
  );
  if (matching.length > 1) throw new Error("ambiguous CAT-34 backfill contract");
  return matching[0] ?? null;
}

export function selectRehearsal(changed, before, after) {
  if (changed.some((file) => productPaths.has(file))) return true;
  if (!changed.includes(ledgerPath)) return false;
  // A shared ledger append for another module is not a Product change.
  // A removed/changed CAT-34 entry always selects its own rehearsal.
  return !isDeepStrictEqual(productContract(before()), productContract(after()));
}

function git(...args) {
  return execFileSync("git", args, { encoding: "utf8" });
}

function main() {
  const [base, head, output] = process.argv.slice(2);
  if (![base, head].every((sha) => /^[0-9a-f]{40}$/.test(sha ?? "")) || !output) {
    throw new Error("expected exact PR base/head SHA and GITHUB_OUTPUT");
  }
  if (git("rev-parse", "HEAD").trim() !== head) throw new Error("unexpected checked-out SHA");
  const changed = git("diff", "--name-only", "--no-renames", "-z", base, head)
    .split("\0")
    .filter(Boolean);
  const active = selectRehearsal(
    changed,
    () => git("show", `${base}:${ledgerPath}`),
    () => git("show", `${head}:${ledgerPath}`),
  );
  console.log(active ? "CAT-34 relevant paths or backfill contract changed; rehearse PostgreSQL."
    : "CAT-34 contract unchanged; source checked, no redundant PostgreSQL rehearsal.");
  appendFileSync(output, `rehearse=${active}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
