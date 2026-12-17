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
    failures.push(`${relativePath}: required HTTP checkout runtime file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireText(source, marker, description) {
  if (!source.includes(marker)) failures.push(`${description}: missing ${marker}`);
}

function findFunctionBody(source, functionName) {
  const signature = new RegExp(`(?:pub\\s+)?(?:async\\s+)?fn\\s+${functionName}\\s*\\(`, "g");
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

const runtimePath = "crates/modules/rustok-commerce/src/controllers/mod.rs";
const checkoutPath = "crates/modules/rustok-commerce/src/controllers/store/checkout.rs";
const stagedPath = "crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs";
const registryPath = "crates/modules/rustok-product/contracts/product-fba-registry.json";
const planPath = "crates/modules/rustok-product/docs/implementation-plan.md";
const runtime = read(runtimePath);
const checkout = read(checkoutPath);
const staged = read(stagedPath);
const registrySource = read(registryPath);
const plan = read(planPath);

for (const marker of [
  "product_catalog_read_runtime: rustok_product::ProductCatalogReadRuntime",
  "shared_get::<rustok_product::ProductCatalogReadRuntime>()",
  "fn product_catalog_read_runtime(&self)",
  "self.product_catalog_read_runtime.clone()",
]) {
  requireText(runtime, marker, "Commerce HTTP runtime");
}

if (!/\.shared_get::<rustok_product::ProductCatalogReadRuntime>\(\)\s*\.ok_or\(\s*CommerceControllerError::MissingHostDependency\(\s*"ProductCatalogReadRuntime"\s*,?\s*\)\s*,?\s*\)\?/.test(runtime)) {
  failures.push("Commerce HTTP runtime must require the host-selected ProductCatalogReadRuntime");
}

const handlerBody = findFunctionBody(checkout, "complete_cart_checkout");
if (!handlerBody) {
  failures.push("Commerce HTTP checkout handler body is missing");
} else {
  requireText(
    handlerBody,
    "complete_storefront_checkout_input_with_product_runtime",
    "Commerce HTTP checkout handler",
  );
  requireText(
    handlerBody,
    ".with_product_catalog_read_runtime(runtime.product_catalog_read_runtime())",
    "Commerce HTTP checkout handler",
  );
  if (handlerBody.includes("complete_storefront_checkout_input(")) {
    failures.push("Commerce HTTP checkout must not call the compatibility wrapper");
  }
  if (handlerBody.includes("CatalogService::new")) {
    failures.push("Commerce HTTP checkout must not construct CatalogService");
  }
}

const composedBody = findFunctionBody(
  staged,
  "complete_storefront_checkout_input_with_product_runtime",
);
if (!composedBody) {
  failures.push("Commerce composed staged checkout body is missing");
} else if (composedBody.includes("CatalogService::new")) {
  failures.push("Commerce composed staged checkout must not construct CatalogService");
}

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
  for (const consumer of ["commerce-checkout-http", "commerce-checkout-graphql"]) {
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
  "Commerce HTTP checkout",
  "mounted Commerce GraphQL checkout",
  "checkout consumer source cutover is complete",
  "verify-product-http-checkout-catalog-runtime.mjs",
]) {
  requireText(plan, marker, "Product implementation plan");
}

if (failures.length > 0) {
  console.error("product HTTP checkout catalog runtime verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("product HTTP checkout catalog runtime verification passed");
