#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const scriptPath = path.resolve(
  "scripts/verify/verify-product-graphql-checkout-catalog-runtime.mjs",
);

function write(root, relativePath, content) {
  const filePath = path.join(root, relativePath);
  mkdirSync(path.dirname(filePath), { recursive: true });
  writeFileSync(filePath, content);
}

function fixture(options = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-product-graphql-checkout-"));
  const runtimeSource = options.missingRuntime
    ? "pub struct CommerceGraphqlRuntimeData;"
    : `
      struct CommerceGraphqlRuntimeData { product_catalog_read_port: Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>> }
      fn selected_product_read_from_host() { host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>(); }
      pub(crate) fn selected_product_catalog_read_port() { ${options.inputsFirst ? "return selected_product_read_from_host(inputs.host()); return data.product_catalog_read_port.clone();" : "return data.product_catalog_read_port.clone(); return selected_product_read_from_host(inputs.host());"} }
    `;
  write(root, "crates/modules/rustok-commerce/src/graphql_runtime.rs", runtimeSource);
  const wrapperCatalog = options.wrapperCatalog ? "CatalogService::new;" : "";
  const mutationScope = options.missingScope
    ? ""
    : ".with_product_catalog_read_port(selected_product_catalog_read_port());";
  write(
    root,
    "crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs",
    `pub async fn complete_storefront_checkout_input() { runtime.selected_product_catalog_read_port(); ${wrapperCatalog} }`,
  );
  write(
    root,
    "crates/modules/rustok-commerce/src/graphql/mutations/checkout.rs",
    options.mutationCatalog
      ? "async fn complete_storefront_checkout() { CatalogService::new; }"
      : `async fn complete_storefront_checkout() { ${mutationScope} complete_storefront_checkout_input(); }`,
  );
  const complete = options.registryPending
    ? ["commerce-checkout-http"]
    : [
        "ai-product",
        "marketplace-listing",
        "order-storefront-native",
        "commerce-checkout-http",
        "commerce-checkout-graphql",
      ];
  write(
    root,
    "crates/modules/rustok-product/contracts/product-fba-registry.json",
    JSON.stringify({
      evidence: {
        graphql_checkout_runtime_verifier:
          "scripts/verify/verify-product-graphql-checkout-catalog-runtime.mjs",
      },
      runtime_composition: {
        source_complete_consumers: complete,
        pending_consumers: options.registryPending ? ["commerce-checkout-graphql"] : [],
        status: options.registryPending
          ? "source_complete_consumer_cutover_partial"
          : "source_complete_consumer_cutover_complete",
      },
    }),
  );
  write(
    root,
    "crates/modules/rustok-product/docs/implementation-plan.md",
    options.omitPlan
      ? "Product plan"
      : "mounted Commerce GraphQL checkout resolver-scoped task-local checkout consumer source cutover is complete verify-product-graphql-checkout-catalog-runtime.mjs sanitized packet for the configured separate-process profile still needs to be retained",
  );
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
    assert.notEqual(result.status, 0, "expected GraphQL checkout mutation to fail");
    assert.match(result.stderr, pattern);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("GraphQL checkout runtime guard accepts canonical fixture", () => {
  const root = fixture();
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("GraphQL checkout guard rejects missing schema runtime", () => {
  reject({ missingRuntime: true }, /Commerce GraphQL runtime/);
});

test("GraphQL checkout guard rejects missing resolver scope", () => {
  reject({ missingScope: true }, /checkout mutation/);
});

test("GraphQL checkout guard rejects Product construction in wrapper", () => {
  reject({ wrapperCatalog: true }, /must not construct CatalogService/);
});

test("GraphQL checkout guard rejects Product construction in mutation", () => {
  reject({ mutationCatalog: true }, /mutation must not construct CatalogService/);
});

test("GraphQL checkout guard rejects stale registry state", () => {
  reject({ registryPending: true }, /source-complete|pending consumers/);
});

test("GraphQL checkout guard rejects missing plan handoff", () => {
  reject({ omitPlan: true }, /Product implementation plan/);
});

test("GraphQL checkout rejects alternate inputs overriding mounted Product selection", () => {
  reject({ inputsFirst: true }, /prioritize mounted data/);
});
