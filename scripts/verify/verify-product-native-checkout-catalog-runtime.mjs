#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function read(relativePath) {
  const absolutePath = path.join(repoRoot, relativePath);
  if (!existsSync(absolutePath)) {
    failures.push(`${relativePath}: required native checkout runtime file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireText(source, marker, description) {
  if (!source.includes(marker)) failures.push(`${description}: missing ${marker}`);
}

function findFunctionBody(source, functionName) {
  const signature = new RegExp(`pub\\s+async\\s+fn\\s+${functionName}\\s*\\(`, "g");
  const match = signature.exec(source);
  if (!match) return null;
  const openBrace = source.indexOf("{", match.index);
  if (openBrace === -1) return null;
  let depth = 0;
  for (let index = openBrace; index < source.length; index += 1) {
    if (source[index] === "{") depth += 1;
    if (source[index] === "}") {
      depth -= 1;
      if (depth === 0) return source.slice(openBrace + 1, index);
    }
  }
  return null;
}

const stagedPath = "crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs";
const nativePath = "crates/modules/rustok-order/storefront/src/transport/native_server_adapter/server_functions.rs";
const cargoPath = "crates/modules/rustok-order/storefront/Cargo.toml";
const registryPath = "crates/modules/rustok-product/contracts/product-fba-registry.json";
const planPath = "crates/modules/rustok-product/docs/implementation-plan.md";
const staged = read(stagedPath);
const native = read(nativePath);
const cargo = read(cargoPath);
const registrySource = read(registryPath);
const plan = read(planPath);

const checkoutRuntime = read("crates/modules/rustok-commerce/src/storefront_checkout_runtime.rs");
const composedBody = findFunctionBody(staged, "complete_storefront_checkout_input");
if (!composedBody) {
  failures.push("Commerce staged checkout: composed input function body is missing");
} else {
  for (const marker of ["StorefrontCheckoutPricingResolver::new", "runtime.selected_pricing_read_port()", "runtime.selected_product_catalog_read_port()", "CheckoutPlanBuilder::with_selected_region", "product_catalog_read_port", "read_completed_checkout("]) {
    requireText(composedBody, marker, "Commerce composed checkout body");
  }
  if (/CatalogService::new|ProductCatalogReadRuntime/.test(composedBody)) failures.push("Commerce composed checkout body must not construct CatalogService or carry Product runtime");
}
const wrapper = findFunctionBody(staged, "complete_storefront_checkout");
if (!wrapper) failures.push("Commerce checkout wrapper is missing");
else {
  requireText(wrapper, "complete_storefront_checkout_input(", "Commerce checkout wrapper");
  if (/CatalogService::new|ProductCatalogReadRuntime/.test(wrapper)) failures.push("Commerce checkout wrapper must not construct CatalogService or carry Product runtime");
}
for (const marker of ["from_host_shipping_option_reader(&runtime_ctx, event_bus)", ".with_host_pricing_read_port(&runtime_ctx)", "storefront_staged_checkout_runtime::complete_storefront_checkout("]) {
  requireText(native, marker, "Order native checkout");
}
if (/CatalogService::new|ProductCatalogReadRuntime|rustok_product::/.test(native)) failures.push("Order native checkout must not import or construct Product runtime");
for (const marker of ["product_catalog_read_port: Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>", "host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>()", ".flatten()", ".with_product_catalog_read_port("]) {
  requireText(checkoutRuntime, marker, "Commerce host-selected checkout Product port");
}
const hostConstructor = checkoutRuntime.slice(checkoutRuntime.indexOf("pub fn from_host_shipping_option_reader("), checkoutRuntime.indexOf("pub(crate) fn cart_shipping_runtime("));
if (/ProductCatalogReadRuntime|CatalogService::new|unwrap_or_else/.test(hostConstructor)) failures.push("Commerce host-selected checkout must not fallback to Product runtime");
if (/["']dep:rustok-product["']|^rustok-product\s*=/m.test(cargo)) failures.push("Order storefront SSR dependency must not import Product runtime");

let registry;
try {
  registry = JSON.parse(registrySource);
} catch (error) {
  failures.push(`Product FBA registry is invalid JSON: ${error.message}`);
}
if (registry) {
  const composition = registry.runtime_composition ?? {};
  const complete = composition.source_complete_consumers ?? [];
  const pending = composition.pending_consumers ?? [];
  for (const consumer of [
    "order-storefront-native",
    "commerce-checkout-http",
    "commerce-checkout-graphql",
  ]) {
    if (!complete.includes(consumer)) {
      failures.push(`Product FBA registry must mark ${consumer} source-complete`);
    }
  }
  if (pending.length !== 0) {
    failures.push("Product FBA registry must have no pending checkout consumers");
  }
  if (composition.status !== "source_complete_consumer_cutover_complete") {
    failures.push("Product FBA registry must record completed consumer cutover");
  }
}
for (const marker of [
  "Order storefront native checkout",
  "checkout consumer source cutover is complete",
  "verify-product-native-checkout-catalog-runtime.mjs",
]) {
  requireText(plan, marker, "Product implementation plan");
}

if (failures.length > 0) {
  console.error("product native checkout catalog runtime verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log("product native checkout catalog runtime verification passed");
