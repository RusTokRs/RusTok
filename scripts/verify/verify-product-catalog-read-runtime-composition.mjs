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
    failures.push(`${relativePath}: required runtime-composition file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireAll(source, markers, description) {
  for (const marker of markers) {
    if (!source.replace(/\s+/g, "").replace(/,\)/g, ")").includes(marker.replace(/\s+/g, "").replace(/,\)/g, ")"))) failures.push(`${description}: missing ${marker}`);
  }
}

function forbid(source, marker, description) {
  if (source.includes(marker)) failures.push(`${description}: forbidden ${marker}`);
}

const runtimePath = "crates/modules/rustok-product/src/runtime.rs";
const libPath = "crates/modules/rustok-product/src/lib.rs";
const httpPortPath = "crates/modules/rustok-product/src/storefront_http_read_port.rs";
const publishedPortsPath = "crates/modules/rustok-product/ports/src/ports.rs";
const protoPath = "crates/modules/rustok-product/ports/proto/rustok/product/product_catalog.proto";
const deploymentPath = "apps/server/src/services/product_catalog_deployment.rs";
const servicePath = "crates/modules/rustok-product/src/bin/service.rs";
const tagPortPath = "crates/modules/rustok-product/src/storefront_tag_read_port.rs";
const publishedTagPath = "crates/modules/rustok-product/ports/src/storefront_tags.rs";
const hostPath = "apps/server/src/services/commerce_provider_runtime.rs";
const registryPath = "crates/modules/rustok-product/contracts/product-fba-registry.json";
const planPath = "crates/modules/rustok-product/docs/implementation-plan.md";
const runtime = read(runtimePath);
const lib = read(libPath);
const httpPort = read(httpPortPath);
const tagPort = read(tagPortPath);
const host = read(hostPath);
const registry = read(registryPath);
const plan = read(planPath);

requireAll(read("crates/modules/rustok-product/ports/src/types.rs"), [
  "pub enum ProductCatalogReadProfile",
  "EmbeddedNative",
  "External",
], "published Product read profile");
requireAll(runtime, [
  "ProductCatalogReadProfile, ProductStorefrontCatalogListPort",

  "pub struct ProductCatalogReadRuntime",
  "storefront_http_read_port: Option<Arc<dyn ProductStorefrontHttpReadPort>>",
  "storefront_tag_read_port: Option<Arc<dyn ProductStorefrontTagReadPort>>",
  "pub fn in_process",
  ".with_storefront_http_read_port(catalog.clone())",
  ".with_storefront_tag_read_port(catalog.clone())",
  "pub fn external",
  "pub fn read_port",
  "pub fn with_storefront_http_read_port",
  "pub fn storefront_http_read_port",
  "pub fn storefront_tag_read_port",
  "pub const fn profile",
], "Product owner runtime");
requireAll(lib, [
  "mod runtime;",
  "mod storefront_http_read_port;",
  "mod storefront_tag_read_port;",
  "ProductCatalogReadProfile",
  "ProductCatalogReadRuntime",
  "ProductStorefrontHttpReadPort",
  "LegacyStorefrontHttpProductsRequest",
  "ProductStorefrontTagReadPort",
  "ProductStorefrontTagHydrationRequest",
], "Product public exports");
requireAll(read(publishedPortsPath), [
  "pub trait ProductStorefrontHttpReadPort",
  "LegacyStorefrontHttpProductsRequest",
], "published Product Storefront HTTP port");
requireAll(read(protoPath), [
  "rpc ListLegacyStorefrontHttpProducts(",
  "rpc ListLegacyStorefrontProducts(",
], "legacy storefront gRPC operations");
requireAll(read(deploymentPath), [
  ".with_storefront_http_read_port(provider.clone())",
], "host-selected gRPC Storefront HTTP capability");
requireAll(read(servicePath), [
  ".with_storefront_http_read_port(provider.clone())",
], "standalone gRPC Storefront HTTP capability");
requireAll(httpPort, [
  "impl ProductStorefrontHttpReadPort for CatalogService",
  "MAX_LEGACY_STOREFRONT_HTTP_PRODUCTS_PER_PAGE: u64 = 100",
  "context.require_policy(PortCallPolicy::read())?",
  "crate::services::catalog::helpers::product_channel_visibility_condition(",
], "Product optional Storefront HTTP capability");
if (!/\.load_product_tag_map\(\s*tenant_id,\s*&products,\s*locale,\s*Some\(fallback_locale\),\s*Some\(context\)\s*,?\s*\)/.test(httpPort)) {
  failures.push("Product HTTP list must forward its context to tag projection");
}

requireAll(read(publishedTagPath), [
  "pub trait ProductStorefrontTagReadPort",
  "MAX_STOREFRONT_TAG_HYDRATION_PRODUCTS: usize = 48",
], "Published Product Storefront tag capability");
requireAll(tagPort, [
  "impl ProductStorefrontTagReadPort for CatalogService",
  ".load_product_tag_map(",
], "Product optional Storefront tag capability");
requireAll(host, [
  "host.shared_get::<rustok_product::ProductCatalogReadRuntime>()",
  "server.shared_get::<rustok_product::ProductCatalogReadRuntime>()",
  "rustok_product::ProductCatalogReadRuntime::in_process",
  "select_product_capability(&host, server, selected, Some(runtime.read_port()))",
  "select_product_capability( &host, server, selected, Some(runtime.storefront_detail_read_port()), )",
  "select_product_capability(&host, server, selected, runtime.storefront_http_read_port())",
  "select_product_capability(&host, server, selected, Some(list.clone()))",
  ".with_shared_value(detail_port)",
  ".with_shared_value(http_read)",
  ".with_shared_value(selected_list)",
  "None::<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>",
  '"MarketplaceListingRuntime"',
  "preserves_host_selected_external_product_catalog_runtime",
  "ProductCatalogReadProfile::External",
], "host composition");
const connector = read('crates/modules/rustok-distribution/src/ai_product.rs');
requireAll(connector, ["shared_get::<ProductCatalogReadRuntime>()", "read.read_port()"], "AI Product binding's selected read owner");
forbid(host, "SharedAiProductCatalogReadPort", "host must not bind Product directly to AI");
forbid(
  host,
  "let product_reader: Arc<dyn rustok_product::ProductCatalogReadPort> = Arc::new(",
  "host composition must not construct a parallel Marketplace Product provider",
);
forbid(
  host,
  '.expect("ProductCatalogReadRuntime must be initialized',
  "host composition must report a missing Product Catalog read runtime as a typed error",
);
forbid(
  host,
  "ProductCatalogReadRuntime must be initialized before marketplace listing",
  "host composition must not abort the process when the Product Catalog read runtime is missing",
);
forbid(
  host,
  "rustok_product::CatalogService::new(server.db_clone(), event_bus)",
  "host composition must not construct a parallel AI Product provider",
);
requireAll(registry, [
  '"runtime_composition"',
  '"runtime": "ProductCatalogReadRuntime"',
  '"embedded_native"',
  '"external"',
  '"ai-product"',
  '"marketplace-listing"',
  '"commerce-checkout-http"',
  '"commerce-checkout-graphql"',
  '"order-storefront-native"',
  '"pending_consumers": []',
  '"status": "source_complete_consumer_cutover_complete"',
], "Product FBA registry");
requireAll(plan, [
  "ProductCatalogReadRuntime",
  "AI,",
  "sanitized packet for the configured separate-process profile still needs to be retained",
  "verify-product-catalog-read-runtime-composition.mjs",
], "Product implementation plan");
// the plan is a wrapped markdown document; the sentence is matched across a line break.
if (!/checkout consumer\s+source cutover is complete/.test(plan)) {
  failures.push(
    "Product implementation plan: missing checkout consumer source cutover is complete",
  );
}

const externalStart = runtime.indexOf("pub fn external(read_port: Arc<dyn ProductCatalogReadPort>)");
const withHttpStart = runtime.indexOf("pub fn with_storefront_http_read_port(");
const withTagStart = runtime.indexOf("pub fn with_storefront_tag_read_port(");
if (externalStart < 0 || withHttpStart <= externalStart) {
  failures.push("Product owner runtime: external/HTTP capability boundaries are missing");
} else if (runtime.slice(externalStart, withHttpStart).includes("with_storefront_http_read_port")) {
  failures.push("Product owner runtime: external profile must not silently install embedded HTTP list capability");
}
if (externalStart < 0 || withTagStart <= externalStart) {
  failures.push("Product owner runtime: external/tag capability boundaries are missing");
} else if (runtime.slice(externalStart, withTagStart).includes("with_storefront_tag_read_port")) {
  failures.push("Product owner runtime: external profile must not silently install embedded tag hydration");
}

if (failures.length > 0) {
  console.error("product catalog read runtime composition verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("product catalog read runtime composition verification passed");
