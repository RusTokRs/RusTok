#!/usr/bin/env node
/**
 * Behavioural tests for the shared data-table host gate.
 *
 * The gate is a source analyser, so these tests feed it the real tree and then mutate one thing at a
 * time: a duplicated table wiring, a lost page size, a hand-rolled page count, a new raw `<Table>`,
 * a Rust dependency that drops `default-features = false`, and a `csr` feature that stops forwarding
 * the adapter. Each mutation must produce the failure the gate promises, and the untouched tree must
 * stay green — otherwise the gate is decorative.
 */

import { test } from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  collectSources,
  evaluateHostRules,
  defaultRepoRoot,
  PAGINATED_TABLES,
  SHELL,
  STATIC_TABLES,
} from "./verify-product-next-data-table-host.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "../..");
assert.equal(repoRoot, defaultRepoRoot, "the gate must resolve the repository it lives in");

const base = collectSources(repoRoot);

const clone = (sources) => new Map(sources);

function failuresAfter(mutate) {
  const { files, manifests } = { files: clone(base.files), manifests: clone(base.manifests) };
  mutate(files, manifests);
  return evaluateHostRules({ files, manifests });
}

const find = (failures, fragment) => failures.find((failure) => failure.includes(fragment));
const PAGINATION_SOURCE = "apps/next-frontend/packages/rustok-product/src/catalog/pagination.ts";
const STATIC_GRID_SOURCE = "UI/next/components/StaticGrid.tsx";

test("the checked-in tree satisfies every table-host rule", () => {
  assert.deepEqual(evaluateHostRules(base), []);
});

test("an unfloored last-page calculation must reject empty totals and invalid page sizes before division", () => {
  const original = base.files.get(PAGINATION_SOURCE);
  assert.ok(original, "the Product pagination source must be collected");
  for (const unguarded of [
    original.replace(
      "page < 1 || perPage < 1 || total < 1 || itemCount < 1",
      "page < 1 || total < 1 || itemCount < 1",
    ),
    original.replace(
      "page < 1 || perPage < 1 || total < 1 || itemCount < 1",
      "page < 1 || perPage < 1 || itemCount < 1",
    ),
  ]) {
    assert.notEqual(unguarded, original, "both positive bounds must exist in the baseline");
    const failures = failuresAfter((files) => files.set(PAGINATION_SOURCE, unguarded));
    assert.ok(
      find(failures, PAGINATION_SOURCE + ": divides by a page size without clamping to one page or rejecting empty totals and invalid page sizes before division"),
      "removing either division precondition must be rejected",
    );
  }
});

test("the static grid empty and expanded rows account for bulk selection", () => {
  const original = base.files.get(STATIC_GRID_SOURCE);
  assert.ok(original, "the shared StaticGrid source must be collected");
  const withoutBulkColumn = original.replace(
    "columns.length + (bulk ? 1 : 0)",
    "columns.length",
  );
  assert.notEqual(withoutBulkColumn, original, "the bulk-aware span must exist in the baseline");
  const failures = failuresAfter((files) => files.set(STATIC_GRID_SOURCE, withoutBulkColumn));
  assert.ok(
    find(failures, STATIC_GRID_SOURCE + ": empty and expanded rows must span visible columns and the optional bulk-selection column"),
    "the span must include the optional bulk-selection column",
  );
});

test("the static grid must use its shared span for both empty and expanded rows", () => {
  const original = base.files.get(STATIC_GRID_SOURCE);
  assert.ok(original, "the shared StaticGrid source must be collected");
  const missingUse = original.replace("colSpan={colSpan}", "colSpan={1}");
  assert.notEqual(missingUse, original, "the shared span must be used by the rows");
  const failures = failuresAfter((files) => files.set(STATIC_GRID_SOURCE, missingUse));
  assert.ok(
    find(failures, STATIC_GRID_SOURCE + ": empty and expanded rows must span visible columns and the optional bulk-selection column"),
    "both row types must use the computed span",
  );
});

test("the paginated wrappers are one-liners over the shell with their own configuration", () => {
  for (const { file, pageSize, pageSizeConstant, debounceMs } of PAGINATED_TABLES) {
    const content = base.files.get(file);
    assert.ok(content, `${file} must exist`);
    assert.match(content, /DataTableShell/, `${file} must render through the shell`);
    assert.doesNotMatch(content, /useDataTable\(/, `${file} must not call the hook itself`);
    if (pageSize !== undefined) {
      assert.match(content, new RegExp(`defaultPageSize=\\{${pageSizeConstant ?? pageSize}\\}`));
    }
    if (debounceMs !== undefined) assert.match(content, new RegExp(`debounceMs=\\{${debounceMs}\\}`));
  }
});

test("a duplicated table wiring is rejected", () => {
  const duplicate = "apps/next-admin/src/features/example/duplicate-table.tsx";
  const failures = failuresAfter((files) => {
    files.set(
      duplicate,
      [
        "'use client';",
        "import { parseAsInteger, useQueryState } from 'nuqs';",
        "import { useDataTable } from '@/shared/hooks/use-data-table';",
        "export function DuplicateTable() {",
        "  const [pageSize] = useQueryState('perPage', parseAsInteger.withDefault(20));",
        "  const { table } = useDataTable({ pageCount: 1, shallow: false });",
        "  return null;",
        "}",
        "",
      ].join("\n"),
    );
  });
  assert.ok(find(failures, duplicate), `expected a failure naming ${duplicate}`);
  assert.ok(find(failures, SHELL), "the failure must point at the single owner");
});

test("a wrapper that keeps its own page-count maths is rejected", () => {
  const victim = PAGINATED_TABLES[3].file;
  const failures = failuresAfter((files) => {
    files.set(
      victim,
      files.get(victim).replace(
        "    <DataTableShell",
        "    const pageCount = Math.ceil(totalItems / pageSize);\n    return (\n    <DataTableShell",
      ),
    );
  });
  assert.ok(find(failures, `${victim}: divides by a page size`), "unfloored page count must fail");
});

test("a wrapper that loses its page size or debounce is rejected", () => {
  const sized = PAGINATED_TABLES.find(({ pageSize }) => pageSize !== undefined).file;
  const debounced = PAGINATED_TABLES.find(({ debounceMs }) => debounceMs !== undefined).file;

  const lostSize = failuresAfter((files) => {
    files.set(
      sized,
      files.get(sized).replace(/\s*defaultPageSize=\{[^}]+\}/, ""),
    );
  });
  assert.ok(find(lostSize, `${sized}: lost its page size`));

  const lostDebounce = failuresAfter((files) => {
    files.set(
      debounced,
      files.get(debounced).replace(new RegExp(`\\s*debounceMs=\\{\\d+\\}`), ""),
    );
  });
  assert.ok(find(lostDebounce, `${debounced}: lost its debounce`));
});

test("the user directory keeps its shared default page size", () => {
  const { file, pageSize, pageSizeConstant } = PAGINATED_TABLES.find(
    ({ pageSizeConstant }) => pageSizeConstant === "USERS_DEFAULT_PAGE_SIZE",
  );
  const failures = failuresAfter((files) => {
    files.set(
      file,
      files.get(file).replace(
        `const ${pageSizeConstant} = ${pageSize};`,
        `const ${pageSizeConstant} = ${pageSize + 1};`,
      ),
    );
  });
  assert.ok(find(failures, `${file}: lost its page size`));

  const bypassedDefault = failuresAfter((files) => {
    files.set(
      file,
      files.get(file).replace(`defaultPageSize={${pageSizeConstant}}`, `defaultPageSize={${pageSize}}`),
    );
  });
  assert.ok(find(bypassedDefault, `${file}: lost its page size`));
});

test("a static table that goes back to its own markup is rejected", () => {
  const victim = STATIC_TABLES[0];
  const failures = failuresAfter((files) => {
    files.set(victim, `${files.get(victim)}\nfunction Legacy() {\n  return <Table><TableBody /></Table>;\n}\n`);
  });
  assert.ok(find(failures, `${victim}: still builds its own <Table> markup`));
});

test("raw table markup outside the host is rejected", () => {
  for (const host of ["next-admin", "next-frontend"]) {
    const offender = `apps/${host}/src/features/example/legacy-table.tsx`;
    for (const markup of ["<Table><TableBody /></Table>", "<table><tbody /></table>"]) {
      const added = failuresAfter((files) => {
        files.set(offender, `export const Legacy = () => ${markup};\n`);
      });
      assert.ok(find(added, "files build raw table markup"));
      assert.ok(find(added, offender));
    }
  }
});

test("removing the shell is rejected instead of silently passing", () => {
  const failures = failuresAfter((files) => {
    files.delete(SHELL);
  });
  assert.ok(find(failures, SHELL), "the missing owner must be reported");
});

test("a Rust dependency that drops default-features = false is rejected", () => {
  const victim = "crates/modules/rustok-brand/admin/Cargo.toml";
  const failures = failuresAfter((_, manifests) => {
    manifests.set(
      victim,
      manifests.get(victim).replace(
        'rustok-grid-leptos = { workspace = true, default-features = false }',
        "rustok-grid-leptos.workspace = true",
      ),
    );
  });
  assert.ok(find(failures, victim), "a workspace-inherited grid dependency must fail");
  assert.ok(find(failures, "default-features = false"));
});

test("a feature that stops forwarding the adapter is rejected, the adapter itself is exempt", () => {
  const victim = "crates/modules/rustok-workflow/admin/Cargo.toml";
  const original = base.manifests.get(victim);
  assert.ok(original, "the workflow admin manifest must be collected");
  for (const feature of ["hydrate", "ssr", "csr"]) {
    const forwarding = new RegExp(`,\\s*"rustok-grid-leptos/${feature}"(?=\\s*[,\\]])`);
    const modified = original.replace(forwarding, "");
    assert.notEqual(modified, original, `the baseline must forward ${feature}`);
    const failures = failuresAfter((_, manifests) => manifests.set(victim, modified));
    assert.deepEqual(failures, [
      `${victim}: feature "${feature}" must forward "rustok-grid-leptos/${feature}"`,
    ]);
  }

  const adapter = "crates/ui/rustok-grid/leptos/Cargo.toml";
  assert.ok(base.manifests.has(adapter), "the adapter manifest must be collected");
  assert.deepEqual(
    failuresAfter((_, manifests) => {
      manifests.set(adapter, `${manifests.get(adapter)}\n# untouched\n`);
    }),
    [],
    "the adapter keeps the ssr package default and must not be flagged",
  );
});

test("the workspace root keeps the neutral grid default", () => {
  const failures = failuresAfter((_, manifests) => {
    manifests.set(
      "Cargo.toml",
      manifests
        .get("Cargo.toml")
        .replace(
          'rustok-grid-leptos = { path = "crates/ui/rustok-grid/leptos", default-features = false }',
          'rustok-grid-leptos = { path = "crates/ui/rustok-grid/leptos" }',
        ),
    );
  });
  assert.ok(find(failures, "Cargo.toml: rustok-grid-leptos must set default-features = false"));
});
