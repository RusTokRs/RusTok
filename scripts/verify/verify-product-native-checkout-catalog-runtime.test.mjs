#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const scriptPath = path.resolve(
  "scripts/verify/verify-product-native-checkout-catalog-runtime.mjs",
);

function write(root, relativePath, content) {
  const filePath = path.join(root, relativePath);
  mkdirSync(path.dirname(filePath), { recursive: true });
  writeFileSync(filePath, content);
}

function fixture(options = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-product-native-checkout-"));
  const composedCatalog = options.composedCatalog ? "CatalogService::new" : "";
  const compatibilityCatalog = options.compatibilityCatalog ? "CatalogService::new" : "";
  write(
    root,
    "crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs",
    `
    pub async fn complete_storefront_checkout() { complete_storefront_checkout_input(); ${compatibilityCatalog} }
    pub async fn complete_storefront_checkout_input() { StorefrontCheckoutPricingResolver::new(runtime.selected_pricing_read_port()); runtime.selected_product_catalog_read_port(); CheckoutPlanBuilder::with_selected_region(product_catalog_read_port); read_completed_checkout(); ${composedCatalog} }
    `,
  );
  write(root, "crates/modules/rustok-commerce/src/storefront_checkout_runtime.rs", `
    struct StorefrontCheckoutRuntime { product_catalog_read_port: Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>> }
    pub fn from_host_shipping_option_reader() { ${options.missingSelection ? "" : "host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>().flatten().with_product_catalog_read_port("} ${options.hostFallback ? "ProductCatalogReadRuntime::in_process" : ""} }
    pub(crate) fn cart_shipping_runtime() {}
  `);
  write(
    root,
    "crates/modules/rustok-order/storefront/src/transport/native_server_adapter/server_functions.rs",
    options.nativeDirect
      ? "CatalogService::new"
      : `from_host_shipping_option_reader(&runtime_ctx, event_bus) .with_host_pricing_read_port(&runtime_ctx) storefront_staged_checkout_runtime::complete_storefront_checkout(`,
  );
  write(
    root,
    "crates/modules/rustok-order/storefront/Cargo.toml",
    options.productDependency
      ? `[features]\nhydrate = ["leptos/hydrate"]\nssr = ["leptos/ssr", "dep:rustok-product"]\n[dependencies]\nrustok-product = { workspace = true, optional = true }`
      : `[features]\nhydrate = ["leptos/hydrate"]\nssr = ["leptos/ssr"]\n[dependencies]`,
  );
  const complete = options.registryPending
    ? ["ai-product", "marketplace-listing"]
    : [
        "ai-product",
        "marketplace-listing",
        "order-storefront-native",
        "commerce-checkout-http",
        "commerce-checkout-graphql",
      ];
  const pending = options.registryPending
    ? ["order-storefront-native", "commerce-checkout-http", "commerce-checkout-graphql"]
    : [];
  write(
    root,
    "crates/modules/rustok-product/contracts/product-fba-registry.json",
    JSON.stringify({
      runtime_composition: {
        source_complete_consumers: complete,
        pending_consumers: pending,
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
      : "Order storefront native checkout checkout consumer source cutover is complete verify-product-native-checkout-catalog-runtime.mjs",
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
    assert.notEqual(result.status, 0, "expected native checkout mutation to fail");
    assert.match(result.stderr, pattern);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("native checkout runtime guard accepts canonical fixture", () => {
  const root = fixture();
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("native checkout guard rejects Product construction in composed body", () => {
  reject({ composedCatalog: true }, /must not construct CatalogService/);
});

test("native checkout guard rejects Product construction in compatibility wrapper", () => {
  reject({ compatibilityCatalog: true }, /checkout wrapper must not construct CatalogService/);
});

test("native checkout guard rejects direct native Product construction", () => {
  reject({ nativeDirect: true }, /Order native checkout/);
});

test("native checkout guard rejects direct Product SSR dependency", () => {
  reject({ productDependency: true }, /Order storefront SSR dependency/);
});

test("native checkout guard rejects stale registry pending state", () => {
  reject({ registryPending: true }, /source-complete|pending checkout consumers/);
});

test("native checkout guard rejects missing plan handoff", () => {
  reject({ omitPlan: true }, /Product implementation plan/);
});

test("native checkout guard rejects absent host selection", () => {
  reject({ missingSelection: true }, /host-selected checkout Product port/);
});
test("native checkout guard rejects local fallback", () => {
  reject({ hostFallback: true }, /must not fallback/);
});
