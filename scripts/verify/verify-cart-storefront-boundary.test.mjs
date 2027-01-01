#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { sourcePaths as pricedWritePaths } from "./verify-cart-priced-write-context.mjs";

const scriptPath = path.resolve("scripts/verify/verify-cart-storefront-boundary.mjs");
const repoRoot = path.resolve(".");

function writeFixtureFile(root, relativePath, content) {
  const filePath = path.join(root, relativePath);
  mkdirSync(path.dirname(filePath), { recursive: true });
  writeFileSync(filePath, content);
}

function withFixture(options = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-cart-storefront-boundary-"));
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/lib.rs", `
${options.legacyModApi ? "mod api;" : ""}
pub mod core;
pub mod model;
pub mod transport;
mod ui;
pub use ui::leptos::{CartCheckoutHandoffCard, CartView};
`);
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/core/mod.rs", `
${options.includeLeptosCore ? "use leptos::prelude::*;" : ""}
pub struct CartFetchRequest;
pub struct CartLineItemDecrementRequest;
pub struct CartLineItemMutationRequest;
pub fn parse_cart_id() {}
pub fn parse_line_item_id() {}
`);
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/model.rs", `
pub struct StorefrontCartLineItem {
  pub seller_id: Option<String>,
}
pub struct StorefrontCartShippingOption {
  pub id: String,
  pub name: String,
  pub currency_code: String,
  pub amount: String,
  pub provider_id: String,
  pub active: bool,
}
pub struct StorefrontCartDeliveryGroup {
  pub seller_id: Option<String>,
  pub available_shipping_options: Vec<StorefrontCartShippingOption>,
}
`);
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/ui/leptos.rs", `
use crate::core;
use crate::transport;
pub fn CartView() {
  let _ = transport::fetch_cart;
  ${options.rawApiCall ? "let _ = api::fetch_storefront_cart_graphql;" : ""}
}
pub fn CartCheckoutHandoffCard() {}
`);
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/transport/mod.rs", options.rawApiTransport ? "mod graphql_adapter;\nmod native_server_adapter;\npub async fn fetch_cart() {}\npub async fn decrement_line_item() {}\npub async fn remove_line_item() {}\nuse crate::api;\n" : readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/storefront/src/transport/mod.rs"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/transport/graphql_adapter.rs", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/storefront/src/transport/graphql_adapter.rs"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/transport/graphql_error_safety.rs", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/storefront/src/transport/graphql_error_safety.rs"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/transport/native_server_adapter.rs", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/storefront/src/transport/native_server_adapter.rs"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/transport/native_server_adapter_ssr.rs", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/storefront/src/transport/native_server_adapter_ssr.rs"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/transport/native_server_mapping.rs", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/storefront/src/transport/native_server_mapping.rs"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/transport/buyer_native.rs", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/storefront/src/transport/buyer_native.rs"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-cart/contracts/evidence/storefront-native-error-safety-source.json", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/contracts/evidence/storefront-native-error-safety-source.json"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-cart/contracts/evidence/storefront-graphql-error-safety-source.json", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/contracts/evidence/storefront-graphql-error-safety-source.json"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-cart/contracts/evidence/storefront-graphql-error-safety-source-review.json", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/contracts/evidence/storefront-graphql-error-safety-source-review.json"), "utf8"));
  const providerComposition = "apps/server/src/services/module_event_dispatcher.rs";
  writeFixtureFile(root, providerComposition, readFileSync(path.join(repoRoot, providerComposition), "utf8"));
  for (const file of [
    "crates/modules/rustok-cart/Cargo.toml",
    "crates/modules/rustok-cart/src/shipping_runtime.rs",
    "crates/modules/rustok-cart/src/services/cart.rs",
    "crates/modules/rustok-cart/src/services/cart/helpers.rs",
    "crates/modules/rustok-cart/src/services/marketplace_snapshot.rs",
    "crates/modules/rustok-commerce/src/services/context.rs",
  ]) writeFixtureFile(root, file, readFileSync(path.join(repoRoot, file), "utf8"));
  const commerceCustomer = "crates/modules/rustok-commerce/src/storefront_customer.rs";
  writeFixtureFile(root, commerceCustomer, readFileSync(path.join(repoRoot, commerceCustomer), "utf8"));
  const commerceShipping = "crates/modules/rustok-commerce/src/storefront_shipping.rs";
  writeFixtureFile(root, commerceShipping, readFileSync(path.join(repoRoot, commerceShipping), "utf8"));
  for (const file of pricedWritePaths) {
    writeFixtureFile(root, file, readFileSync(path.join(repoRoot, file), "utf8"));
  }
  writeFixtureFile(root, "crates/modules/rustok-cart/docs/storefront-native-error-safety.md", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/docs/storefront-native-error-safety.md"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-cart/docs/storefront-graphql-error-safety.md", readFileSync(path.join(repoRoot, "crates/modules/rustok-cart/docs/storefront-graphql-error-safety.md"), "utf8"));
  writeFixtureFile(root, "crates/modules/rustok-commerce/docs/implementation-plan.md", readFileSync(path.join(repoRoot, "crates/modules/rustok-commerce/docs/implementation-plan.md"), "utf8"));
  if (options.legacyApi) writeFixtureFile(root, "crates/modules/rustok-cart/storefront/src/api.rs", "pub async fn fetch_storefront_cart_graphql() {}\n");
  writeFixtureFile(root, "crates/modules/rustok-cart/docs/implementation-plan.md", "verify-cart-storefront-boundary.mjs");
  writeFixtureFile(root, "docs/modules/registry.md", "verify-cart-storefront-boundary.mjs");
  writeFixtureFile(root, "package.json", JSON.stringify({
    scripts: {
      "verify:cart:storefront-boundary": "node scripts/verify/verify-cart-storefront-boundary.mjs",
      "test:verify:cart:storefront-boundary": "node scripts/verify/verify-cart-storefront-boundary.test.mjs",
      "test:verify:ffa:ui:migration": "npm run test:verify:cart:storefront-boundary",
    },
  }));
  return root;
}

function runVerifier(root) {
  return spawnSync("node", [scriptPath], {
    cwd: path.resolve("."),
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: "utf8",
  });
}

function withTempFixture(options, assertion) {
  const root = withFixture(options);
  try {
    if (options.mutation) {
      const [file, mutate] = options.mutation;
      const original = readFileSync(path.join(root, file), "utf8");
      const changed = mutate(original);
      assert.notEqual(changed, original, "mutation must actually change the fixture");
      writeFixtureFile(root, file, changed);
    }
    assertion(runVerifier(root));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("cart storefront boundary verifier passes canonical fixture", () => {
  withTempFixture({}, (result) => {
    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.match(result.stdout, /cart storefront boundary verification passed/);
  });
});

test("cart storefront boundary verifier rejects legacy api file", () => {
  withTempFixture({ legacyApi: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /legacy api\.rs/);
  });
});

test("cart storefront boundary verifier rejects legacy api module wiring", () => {
  withTempFixture({ legacyModApi: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /must not wire legacy api adapter/);
  });
});

test("cart storefront boundary verifier rejects Leptos-specific core", () => {
  withTempFixture({ includeLeptosCore: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /core must stay Leptos\/server-function free/);
  });
});

test("cart storefront boundary verifier rejects raw api calls from UI", () => {
  withTempFixture({ rawApiCall: true }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /UI adapter must not call raw transport or services/);
  });
});

const nativePath = "crates/modules/rustok-cart/storefront/src/transport/native_server_adapter.rs";
const ssrPath = "crates/modules/rustok-cart/storefront/src/transport/native_server_adapter_ssr.rs";
const transportPath = "crates/modules/rustok-cart/storefront/src/transport/mod.rs";

for (const [label, file, mutate, expected] of [
  ["commented server binding", nativePath,
    (source) => source.replace(/#\[cfg_attr\([\s\S]+?\)\]/, "/*$&*/"),
    /storefront_cart_native must expose its authenticated SSR\/hydrate server function/],
  ["wrong mutation endpoint", nativePath,
    (source) => source.replace('endpoint = "cart/remove-line-item"', 'endpoint = "cart/wrong"'),
    /storefront_cart_remove_line_item must expose its authenticated SSR\/hydrate server function/],
  ["unprotected native client", nativePath,
    (source) => source.replace("AuthorizedBrowserClient", "OtherBrowserClient"),
    /storefront_cart_native must expose its authenticated SSR\/hydrate server function/],
  ["wrong SSR delegate", nativePath,
    (source) => source.replace("super::native_server_adapter_ssr::storefront_cart_native", "super::other::storefront_cart_native"),
    /storefront_cart_native must delegate to its SSR handler/],
  ["missing SSR handler", ssrPath,
    (source) => source.replace("async fn storefront_cart_native(", "async fn renamed_cart_native("),
    /storefront_cart_native must have an SSR handler implementation/],
  ["unwired SSR module", transportPath,
    (source) => source.replace("mod native_server_adapter_ssr;", ""),
    /transport must wire the SSR-only native handlers/],
]) {
  test(`cart storefront boundary verifier rejects ${label}`, () => {
    withTempFixture({ mutation: [file, mutate] }, (result) => {
      assert.notEqual(result.status, 0);
      assert.match(result.stderr, expected);
    });
  });
}

test("native cart must replace the page channel with the admitted saved channel", () => {
  withTempFixture({
    mutation: [
      "crates/modules/rustok-commerce/src/storefront_shipping.rs",
      (source) => source.replace("context.channel = channel.clone();", "context.channel = None;"),
    ],
  }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /host-selected Cart shipping observation/);
  });
});

test("native cart must not bypass the host-selected provider", () => {
  withTempFixture({
    mutation: [
      "crates/modules/rustok-cart/storefront/src/transport/native_server_adapter_ssr.rs",
      (source) => source.replace(
        "super::buyer_native::selected_cart_storefront_port(&scope.host)\n        .map_err(super::buyer_native::port_error)?",
        "rustok_cart::in_process_cart_storefront_port(scope.host.db_clone())",
      ),
    ],
  }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /storefront_cart_native: selected owner provider/);
  });
});

test("server must publish the Cart port for the native consumer", () => {
  withTempFixture({
    mutation: [
      "apps/server/src/services/module_event_dispatcher.rs",
      (source) => source.replace("extensions.insert(storefront.clone());", "drop(storefront.clone());"),
    ],
  }, (result) => {
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /server-selected Cart provider registration/);
  });
});
