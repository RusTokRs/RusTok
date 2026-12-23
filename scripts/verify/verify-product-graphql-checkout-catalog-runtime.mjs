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
    failures.push(`${relativePath}: required GraphQL checkout runtime file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireText(source, marker, description) {
  if (!source.includes(marker)) failures.push(`${description}: missing ${marker}`);
}

function findFunctionBody(source, functionName) {
  const signature = new RegExp(`(?:pub\\s+)?(?:crate\\s+)?(?:async\\s+)?fn\\s+${functionName}\\s*\\(`, "g");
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

const graphqlRuntimePath = "crates/modules/rustok-commerce/src/graphql_runtime.rs";
const stagedPath = "crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs";
const mutationPath = "crates/modules/rustok-commerce/src/graphql/mutations/checkout.rs";
const registryPath = "crates/modules/rustok-product/contracts/product-fba-registry.json";
const planPath = "crates/modules/rustok-product/docs/implementation-plan.md";
const graphqlRuntime = read(graphqlRuntimePath);
const staged = read(stagedPath);
const mutation = read(mutationPath);
const registrySource = read(registryPath);
const plan = read(planPath);

for (const marker of [
  "product_catalog_read_port: Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>",
  "selected_product_read_from_host(inputs.host())",
  "host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>()",
]) requireText(graphqlRuntime, marker, "Commerce GraphQL runtime");

const scopeHelper = findFunctionBody(graphqlRuntime, "selected_product_catalog_read_port");
if (!scopeHelper) failures.push("Commerce GraphQL runtime: Product scope helper is missing");
else {
  requireText(scopeHelper, "return selected_product_read_from_host(inputs.host())", "Commerce GraphQL Product runtime scope helper");
  requireText(scopeHelper, "return data.product_catalog_read_port.clone()", "Commerce GraphQL Product runtime scope helper");
  if (scopeHelper.indexOf("return data.product_catalog_read_port.clone()") > scopeHelper.indexOf("return selected_product_read_from_host(inputs.host())")) {
    failures.push("Commerce GraphQL checkout must prioritize mounted data over alternate inputs");
  }
}
const wrapperBody = findFunctionBody(staged, "complete_storefront_checkout_input");
if (!wrapperBody) failures.push("Commerce GraphQL checkout pipeline is missing");
else {
  requireText(wrapperBody, "runtime.selected_product_catalog_read_port()", "Commerce GraphQL checkout pipeline");
  if (/CatalogService::new|ProductCatalogReadRuntime/.test(wrapperBody)) failures.push("Commerce GraphQL checkout pipeline must not construct CatalogService or carry Product runtime");
}

const mutationBody = findFunctionBody(mutation, "complete_storefront_checkout");
if (!mutationBody) {
  failures.push("Commerce GraphQL checkout mutation body is missing");
} else {
  requireText(
    mutationBody,
    ".with_product_catalog_read_port(",
    "Commerce GraphQL checkout mutation",
  );
  requireText(
    mutationBody,
    "selected_product_catalog_read_port",
    "Commerce GraphQL checkout mutation",
  );
  requireText(
    mutationBody,
    "complete_storefront_checkout_input(",
    "Commerce GraphQL checkout mutation",
  );
  if (mutationBody.includes("CatalogService::new")) {
    failures.push("Commerce GraphQL checkout mutation must not construct CatalogService");
  }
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
  if (!complete.includes("commerce-checkout-graphql")) {
    failures.push("Product FBA registry must mark commerce-checkout-graphql source-complete");
  }
  if (pending.length !== 0) {
    failures.push("Product FBA registry must have no pending consumers");
  }
  if (composition.status !== "source_complete_consumer_cutover_complete") {
    failures.push("Product FBA registry must record completed consumer cutover");
  }
  if (
    registry.evidence?.graphql_checkout_runtime_verifier !==
    "scripts/verify/verify-product-graphql-checkout-catalog-runtime.mjs"
  ) {
    failures.push("Product FBA registry must link the GraphQL checkout verifier");
  }
}

for (const marker of [
  "mounted Commerce GraphQL checkout",
  "resolver-scoped task-local",
  "checkout consumer source cutover is complete",
  "verify-product-graphql-checkout-catalog-runtime.mjs",
  "sanitized packet for the configured separate-process profile still needs to be retained",
]) {
  requireText(plan, marker, "Product implementation plan");
}

if (failures.length > 0) {
  console.error("product GraphQL checkout catalog runtime verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("product GraphQL checkout catalog runtime verification passed");
