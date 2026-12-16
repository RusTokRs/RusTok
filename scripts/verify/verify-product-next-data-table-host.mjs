#!/usr/bin/env node
/**
 * Source gate for the shared Next admin table hosts.
 *
 * The admin has dozens of tables. Every one of them used to decide for itself how to read the page
 * size from the route, how to compute the page count, how to render a header row, an empty state and
 * a "Previous / Next" bar — and the copies drifted (one of them divided by a page size without a
 * floor, so an empty list reported zero pages). This verifier locks the outcome of the consolidation:
 *
 *   1. Next Admin owns route state for a paginated table (`DataTableShell`). Both Next hosts
 *      use the shared React renderer for static grids (`DataTableStatic`),
 *   2. every known paginated table is a thin wrapper over the shell, with the page size and debounce
 *      it had before the change (so a refactor cannot silently resize a table),
 *   3. the host primitives are the only raw table builders,
 *   4. the Rust side keeps the same contract for the grid crate: every admin crate consumes
 *      `rustok-grid-leptos` without default features and forwards `hydrate`/`ssr`/`csr`, otherwise
 *      feature unification drags the server renderer into a hydrated build.
 *
 * Run with an optional repository root argument: `node verify-...mjs [repoRoot]`.
 */

import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
export const defaultRepoRoot = path.resolve(scriptDir, "../..");

export const HOST_DIR = "apps/next-admin/src/widgets/data-table";
export const SHELL = `${HOST_DIR}/data-table-shell.tsx`;
export const STATIC_HOST = `${HOST_DIR}/data-table-static.tsx`;
const REACT_GRID = "UI/next/components/StaticGrid.tsx";
export const HOST_INDEX = `${HOST_DIR}/index.ts`;
export const TABLE_SHIM = "apps/next-admin/src/components/ui/table/data-table.ts";

/** Host primitives may build raw `<Table>` markup; nothing else may. */
export const HOST_PRIMITIVE_DIRS = [
  "apps/next-admin/src/widgets/data-table/",
  "apps/next-admin/src/components/ui/table/",
  REACT_GRID,
];

/**
 * Paginated tables and the configuration they must keep.
 *
 * `pageSize`/`debounceMs` are `undefined` when the value matches the shell default, so the wrapper
 * stays a one-liner; a non-default value must be passed explicitly in the wrapper.
 * A named page size also serves the caller that parses the list query.
 */
export const PAGINATED_TABLES = [
  {
    file: "apps/next-admin/packages/blog/src/components/post-table/index.tsx",
    pageSize: undefined,
    debounceMs: undefined,
  },
  {
    file: "apps/next-admin/packages/commerce/src/components/orders-table/orders-table.tsx",
    pageSize: undefined,
    debounceMs: undefined,
  },
  {
    file: "apps/next-admin/packages/rustok-product/src/components/products/product-table/product-table.tsx",
    pageSize: undefined,
    debounceMs: undefined,
  },
  {
    file: "apps/next-admin/packages/auth/src/users/components/users-table/users-table.tsx",
    pageSize: 12,
    pageSizeConstant: "USERS_DEFAULT_PAGE_SIZE",
    debounceMs: undefined,
  },
  {
    file: "apps/next-admin/packages/auth/src/oauth-apps/table/oauth-apps-table.tsx",
    pageSize: 10,
    debounceMs: 300,
  },
  {
    file: "apps/next-admin/packages/workflow/src/components/workflows-table/workflows-table.tsx",
    pageSize: 10,
    debounceMs: 300,
  },
  {
    file: "apps/next-admin/packages/workflow/src/components/execution-history.tsx",
    pageSize: 10,
    debounceMs: 300,
  },
  ...[
    "apps/next-admin/packages/blog/src/pages/categories-page.tsx",
    "apps/next-admin/packages/commerce/src/components/fulfillments-table/fulfillments-table.tsx",
    "apps/next-admin/packages/commerce/src/components/payments-table/payments-table.tsx",
    "apps/next-admin/packages/commerce/src/components/refunds-table/refunds-table.tsx",
    "apps/next-admin/packages/digital-key/src/inventory.tsx",
    "apps/next-admin/packages/digital-key/src/orders.tsx",
  ].map((file) => ({ file })),
];

/** Tables that render through the static host instead of the stateful pair. */
export const STATIC_TABLES = [
  "apps/next-admin/packages/rustok-product/src/components/categories/categories-table.tsx",
  "apps/next-admin/packages/rustok-product/src/components/attributes/attributes-table.tsx",
  "apps/next-admin/packages/product-bundles/src/components/bundles/bundles-table.tsx",
  "apps/next-admin/packages/rbac/src/components/permissions-table.tsx",
  "apps/next-admin/packages/brand/src/components/brands/brands-table.tsx",
  "apps/next-admin/packages/commerce/src/components/order-detail/order-detail-view.tsx",
  "apps/next-admin/packages/rustok-product/src/components/attributes/schema-authoring-card.tsx",
  "apps/next-admin/src/features/modules/components/modules-list.tsx",
  "apps/next-frontend/packages/rustok-pricing/src/components/pricing-product-detail.tsx",
  "apps/next-admin/packages/forms/src/pages/forms-page.tsx",
  "apps/next-admin/packages/media/src/pages/media-page.tsx",
  "apps/next-admin/packages/pages/src/pages/pages-page.tsx",
  "apps/next-admin/packages/commerce/src/components/CartPromotionsTemplate.tsx",
  "apps/next-admin/packages/commerce/src/components/OrderChangesTemplate.tsx",
  "apps/next-admin/packages/commerce/src/components/ShippingProfilesTemplate.tsx",
  "apps/next-admin/packages/rbac/src/components/roles-table.tsx",
  "apps/next-admin/packages/product-bundles/src/components/products/product-bundle-card.tsx",
  "apps/next-admin/packages/product-relations/src/components/products/product-relations-card.tsx",
  "apps/next-admin/packages/rustok-product/src/components/products/product-variants-card.tsx",
  "apps/next-admin/packages/search/src/index.tsx",
  "apps/next-admin/packages/translation/src/index.tsx",
];

/** Server-paginated surfaces that use the shared bar instead of hand-rolled buttons. */
export const PAGINATION_BAR_CONSUMERS = [
  "apps/next-admin/packages/product-bundles/src/components/bundles/bundles-table.tsx",
  "apps/next-admin/packages/commerce/src/components/ShippingProfilesTemplate.tsx",
  "apps/next-admin/packages/commerce/src/components/OrderChangesTemplate.tsx",
];

const RAW_TABLE_TAG = /<(?:table|Table)(?=[\s>/])/;
const NEXT_SOURCE_ROOTS = ["apps/next-admin", "apps/next-frontend"];
const CRATE_ROOT = "crates";

function walk(directory, relative, sources, extensions) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    if (entry.name === "node_modules" || entry.name.startsWith(".")) continue;
    const absolute = path.join(directory, entry.name);
    const childRelative = `${relative}/${entry.name}`;
    if (entry.isDirectory()) {
      walk(absolute, childRelative, sources, extensions);
      continue;
    }
    if (extensions.test(entry.name)) sources.set(childRelative, readFileSync(absolute, "utf8"));
  }
}

/** Reads the Next hosts, their shared grid and crate manifests under `root`. */
export function collectSources(root) {
  const files = new Map();
  const manifests = new Map();

  for (const relative of NEXT_SOURCE_ROOTS) {
    walk(path.join(root, relative), relative, files, /\.(ts|tsx)$/);
  }
  const renderer = path.join(root, REACT_GRID);
  if (existsSync(renderer)) files.set(REACT_GRID, readFileSync(renderer, "utf8"));
  walk(
    path.join(root, CRATE_ROOT),
    CRATE_ROOT,
    manifests,
    /^Cargo\.toml$/,
  );
  const workspaceManifest = path.join(root, "Cargo.toml");
  if (existsSync(workspaceManifest)) manifests.set("Cargo.toml", readFileSync(workspaceManifest, "utf8"));

  return { files, manifests };
}

const isHostPrimitive = (relative) =>
  HOST_PRIMITIVE_DIRS.some((prefix) => relative.startsWith(prefix));

/** A last-page division is safe only after a leading guard in the same function rejects empty totals and invalid page sizes. */
function rejectsInvalidPageBoundsBeforeDivision(content, offset) {
  const functionStart = content.lastIndexOf("function ", offset);
  if (functionStart < 0) return false;
  const parametersStart = content.indexOf("(", functionStart);
  if (parametersStart < 0 || parametersStart >= offset) return false;

  let depth = 0;
  let parametersEnd = -1;
  for (let index = parametersStart; index < offset; index += 1) {
    if (content[index] === "(") depth += 1;
    else if (content[index] === ")") {
      depth -= 1;
      if (depth === 0) {
        parametersEnd = index;
        break;
      }
    }
  }
  if (parametersEnd < 0) return false;
  const bodyStart = content.indexOf("{", parametersEnd + 1);
  if (bodyStart < 0 || bodyStart >= offset) return false;

  // Require the guard as the function's first statement: nested or conditional guards do not
  // prove that every path reaching the division has validated both operands.
  const prefix = content.slice(bodyStart + 1, offset);
  const guard = prefix.match(/^\s*if\s*\(([\s\S]*?)\)\s*return\s+null\s*;/);
  return guard !== null &&
    /\bperPage\s*<\s*1\b/.test(guard[1]) &&
    /\btotal\s*<\s*1\b/.test(guard[1]);
}

/** All rules; returns a list of human readable failures (empty means the gate passes). */
export function evaluateHostRules({ files, manifests }) {
  const failures = [];
  const nextFiles = [...files.entries()].filter(
    ([relative]) => !relative.includes("/tests/") && !/\.(?:test|spec)\.[cm]?tsx?$/.test(relative),
  );
  const source = (relative) => files.get(relative);
  const filesMatching = (pattern) =>
    nextFiles.filter(([, content]) => pattern.test(content)).map(([relative]) => relative);

  // 1. One owner of route state, one owner of the page-count maths. The framework hook may keep
  // its own query plumbing, but the table page size is read in exactly one place.
  const routeStateOwners = filesMatching(/useQueryState\(\s*['"]perPage['"]/);
  if (routeStateOwners.length !== 1 || routeStateOwners[0] !== SHELL) {
    failures.push(
      `the table page size must be read in ${SHELL} only, found: ${
        routeStateOwners.join(", ") || "none"
      }`,
    );
  }
  const dataTableOwners = filesMatching(/useDataTable\(/);
  if (dataTableOwners.length !== 1 || dataTableOwners[0] !== SHELL) {
    failures.push(
      `useDataTable must be called from ${SHELL} only, found: ${
        dataTableOwners.join(", ") || "none"
      }`,
    );
  }
  const shell = source(SHELL) ?? "";
  for (const marker of [
    "calculatePageCount(",
    "shallow: clientPagination",
    "parseAsPositiveSafeInteger.withDefault(defaultPageSize)",
  ]) {
    if (!shell.includes(marker)) failures.push(`${SHELL}: missing ${marker}`);
  }
  for (const marker of ["defaultPageSize = 20", "debounceMs = 500", "export function DataTableShell"]) {
    if (!shell.includes(marker)) failures.push(`${SHELL}: missing ${marker}`);
  }
  const unflooredPageCount = nextFiles
    .filter(([relative]) => !isHostPrimitive(relative))
    .filter(([, content]) =>
      [
        ...content.matchAll(
          /Math\.ceil\(\s*[A-Za-z_$][\w$.]*\s*\/\s*(?:pageSize|perPage|page_size)\b/g,
        ),
      ].some((match) => {
        const preceding = content.slice(Math.max(0, match.index - 40), match.index);
        const hasMinimumPageFloor = /Math\.max\(\s*1\s*,\s*$/.test(preceding);
        return !hasMinimumPageFloor &&
          !rejectsInvalidPageBoundsBeforeDivision(content, match.index);
      }),
    )
    .map(([relative]) => relative);
  for (const relative of unflooredPageCount) {
    failures.push(
      relative + ": divides by a page size without clamping to one page or rejecting empty totals and invalid page sizes before division",
    );
  }

  // 2. Every paginated table is a thin wrapper that keeps its page size and debounce.
  for (const { file, pageSize, pageSizeConstant, debounceMs } of PAGINATED_TABLES) {
    const content = source(file);
    if (content === undefined) {
      failures.push(`${file}: paginated table is missing`);
      continue;
    }
    if (!content.includes("DataTableShell")) {
      failures.push(`${file}: must render through DataTableShell`);
    }
    for (const forbidden of ["useDataTable(", "useQueryState(", "Math.ceil("]) {
      if (content.includes(forbidden)) {
        failures.push(`${file}: must not keep its own ${forbidden} wiring`);
      }
    }
    if (pageSize !== undefined) {
      const pageSizeProp = pageSizeConstant ?? pageSize;
      const prop = new RegExp(`\\bdefaultPageSize\\s*=\\s*\\{\\s*${pageSizeProp}\\s*\\}`);
      const definition = pageSizeConstant
        ? new RegExp(`\\bconst\\s+${pageSizeConstant}\\s*=\\s*${pageSize}\\s*;`)
        : null;
      if (!prop.test(content) || (definition && !definition.test(content))) {
        const expectedSize = pageSizeConstant ? ` with ${pageSizeConstant} = ${pageSize}` : "";
        failures.push(`${file}: lost its page size (expected defaultPageSize={${pageSizeProp}}${expectedSize})`);
      }
    }
    if (debounceMs !== undefined && !content.includes(`debounceMs={${debounceMs}}`)) {
      failures.push(`${file}: lost its debounce (expected debounceMs={${debounceMs}})`);
    }
  }

  // 3. The static host owns the header, the empty state and the pagination bar.
  const staticHost = source(STATIC_HOST) ?? "";
  for (const marker of [
    "export { DataTableStatic } from '@iu/StaticGrid'",
    "export function DataTableEmptyState",
    "export function DataTablePaginationBar",
    "export function dataTableRangeLabel",
  ]) {
    if (!staticHost.includes(marker)) failures.push(`${STATIC_HOST}: missing ${marker}`);
  }
  const sharedGrid = source(REACT_GRID) ?? "";
  for (const marker of ["export function DataTableStatic", "emptyState"]) {
    if (!sharedGrid.includes(marker)) failures.push(REACT_GRID + ": missing " + marker);
  }
  const hasBulkAwareColSpan =
    /const\s+colSpan\s*=\s*Math\.max\(\s*1\s*,\s*columns\.length\s*\+\s*\(\s*bulk\s*\?\s*1\s*:\s*0\s*\)\s*\)\s*;/.test(sharedGrid);
  const colSpanUses = [...sharedGrid.matchAll(/colSpan=\{\s*colSpan\s*\}/g)].length;
  if (!hasBulkAwareColSpan || colSpanUses < 2) {
    failures.push(
      REACT_GRID + ": empty and expanded rows must span visible columns and the optional bulk-selection column",
    );
  }
  const hostIndex = source(HOST_INDEX) ?? "";
  for (const exportLine of ["./data-table-shell", "./data-table-static"]) {
    if (!hostIndex.includes(exportLine)) failures.push(`${HOST_INDEX}: must re-export ${exportLine}`);
  }
  for (const file of STATIC_TABLES) {
    const content = source(file);
    if (content === undefined) {
      failures.push(`${file}: static table is missing`);
      continue;
    }
    if (!content.includes("DataTableStatic")) {
      failures.push(`${file}: must render through DataTableStatic`);
    }
    if (RAW_TABLE_TAG.test(content)) {
      failures.push(`${file}: still builds its own <Table> markup`);
    }
  }
  for (const file of PAGINATION_BAR_CONSUMERS) {
    const content = source(file);
    if (content === undefined) {
      failures.push(`${file}: pagination bar consumer is missing`);
      continue;
    }
    if (!content.includes("DataTablePaginationBar")) {
      failures.push(`${file}: must use the shared DataTablePaginationBar`);
    }
    if (/>\s*Previous\s*</.test(content) || />\s*Next\s*</.test(content)) {
      failures.push(`${file}: keeps hand-rolled Previous/Next buttons`);
    }
  }

  // 4. The legacy shim must stay a pure re-export.
  const shim = source(TABLE_SHIM) ?? "";
  if (!shim) {
    failures.push(`${TABLE_SHIM}: shim is missing`);
  } else {
    for (const forbidden of ["useState(", "useDataTable(", "export function", "export const"]) {
      if (shim.includes(forbidden)) {
        failures.push(`${TABLE_SHIM}: shim must stay a re-export, found ${forbidden}`);
      }
    }
  }

  // 5. Raw table markup belongs to the shared hosts.
  const rawTableFiles = filesMatching(RAW_TABLE_TAG)
    .filter((relative) => !isHostPrimitive(relative))
    .sort();
  if (rawTableFiles.length > 0) {
    failures.push(
      `files build raw table markup instead of the host: ${rawTableFiles.join(", ")}`,
    );
  }

  // 6. Rust: one grid crate, no default features, forwarded across the workspace.
  for (const [relative, content] of manifests) {
    if (!content.includes("rustok-grid-leptos")) continue;
    // The adapter's own manifest is where the `ssr` package default lives; consumers opt out.
    if (/name\s*=\s*"rustok-grid-leptos"/.test(content.slice(0, 400))) continue;
    const dependency = content.match(/^rustok-grid-leptos\s*=\s*\{([^}]*)\}/m);
    if (!dependency) {
      failures.push(
        `${relative}: rustok-grid-leptos must be a workspace dependency with default-features = false`,
      );
      continue;
    }
    if (!/default-features\s*=\s*false/.test(dependency[1])) {
      failures.push(
        `${relative}: rustok-grid-leptos must set default-features = false (the ssr default leaks into hydrate builds)`,
      );
    }
    const features = parseFeatures(content);
    for (const feature of ["hydrate", "ssr", "csr"]) {
      const members = features.get(feature);
      if (!members) continue;
      if (!members.some((member) => member === `rustok-grid-leptos/${feature}`)) {
        failures.push(
          `${relative}: feature "${feature}" must forward "rustok-grid-leptos/${feature}"`,
        );
      }
    }
  }

  return failures;
}

/** Minimal TOML feature-table reader: only `[features]` arrays of strings are interpreted. */
function parseFeatures(content) {
  const lines = content.split(/\r?\n/);
  const features = new Map();
  let inFeatures = false;
  let pending = null;
  for (const line of lines) {
    const section = line.match(/^\s*\[([^\]]+)\]\s*$/);
    if (section) {
      inFeatures = section[1].trim() === "features";
      continue;
    }
    if (!inFeatures) continue;
    const entry = line.match(/^\s*([A-Za-z0-9_-]+)\s*=\s*\[(.*)$/);
    if (entry) {
      pending = { name: entry[1], body: entry[2] };
    } else if (pending) {
      pending.body += `\n${line}`;
    } else {
      continue;
    }
    if (pending.body.includes("]")) {
      const values = [...pending.body.matchAll(/"([^"]+)"/g)].map((match) => match[1]);
      features.set(pending.name, values);
      pending = null;
    }
  }
  if (pending) {
    const values = [...pending.body.matchAll(/"([^"]+)"/g)].map((match) => match[1]);
    features.set(pending.name, values);
  }
  return features;
}

function main() {
  const root = process.argv[2] ? path.resolve(process.argv[2]) : defaultRepoRoot;
  if (!NEXT_SOURCE_ROOTS.every((relative) => existsSync(path.join(root, relative)))) {
    console.error(`shared data-table host verification failed:\n- ${root}: not a RusTok checkout`);
    process.exit(2);
  }
  const failures = evaluateHostRules(collectSources(root));
  if (failures.length > 0) {
    console.error("shared data-table host verification failed:");
    for (const failure of failures) console.error(`- ${failure}`);
    process.exit(1);
  }
  console.log("shared data-table host verification passed");
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) main();
