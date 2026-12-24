import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const c = "crates/modules/rustok-commerce/";
const p = "crates/modules/rustok-product/";
export const files = {
  runtime: c + "src/graphql_runtime.rs",
  http: c + "src/controllers/mod.rs",
  checkout: c + "src/storefront_checkout_runtime.rs",
  checkoutCatalog: c + "src/services/checkout_catalog.rs",
  journal: c + "src/services/journaled_checkout.rs",
  parser: p + "ports/src/catalog_query_input.rs",
  media: c + "src/graphql/product_media.rs",
  productCatalog: c + "src/graphql/product_catalog.rs",
  host: "apps/server/src/services/commerce_provider_runtime.rs",
};
export function readSources() {
  return Object.fromEntries(Object.entries(files).map(([key, file]) => [key, fs.readFileSync(path.join(root, file), "utf8")]));
}
const compact = s => s.replace(/\s+/g, "");
export function verifyCommerceProductCatalogBoundary(s) {
  const failures = [];
  const need = (key, source, marker) => {
    if (!compact(source).includes(compact(marker))) failures.push(key + ": missing " + marker);
  };
  const forbid = (key, source, marker) => {
    if (compact(source).includes(compact(marker))) failures.push(key + ": forbidden " + marker);
  };
  const runtime = s.runtime.split("#[cfg(test)]\nmod product_port_selection_tests")[0];
  const http = s.http.replace(/#\[cfg\(test\)\]\s*pub fn in_process\([\s\S]*?(?=\/\/\/ Replaces the stock owner)/, "");
  for (const [key, source] of [["runtime", runtime], ["http", http], ["checkout", s.checkout], ["journal", s.journal.split("#[cfg(test)]")[0]]]) {
    for (const marker of ["ProductCatalogReadRuntime::in_process", "ProductCatalogCommandRuntime::in_process", "shared_get::<ProductCatalogReadRuntime>()", "shared_get::<ProductCatalogCommandRuntime>()", "shared_get::<rustok_product::ProductCatalogReadRuntime>()", "shared_get::<rustok_product::ProductCatalogCommandRuntime>()"])
      forbid(key, source, marker);
  }
  for (const [port, field, select] of [
    ["ProductCatalogReadPort", "product_catalog_read_port", "selected_product_read_from_host"],
    ["ProductCatalogCommandPort", "product_catalog_command_port", "selected_product_command_from_host"],
    ["ProductCatalogSchemaReadPort", "product_schema_read_port", "selected_product_schema_read_from_host"],
    ["ProductCatalogSchemaWritePort", "product_schema_write_port", "selected_product_schema_write_from_host"],
    ["ProductStorefrontDetailReadPort", "product_detail_read_port", "selected_product_detail_from_host"],
  ]) {
    for (const marker of [
      "host.shared_get::<Option<Arc<dyn rustok_product_ports::" + port + ">>>()",
      "ctx.data_opt::<Option<Arc<dyn rustok_product_ports::" + port + ">>>()",
      "return data." + field + ".clone()",
      "return " + select + "(inputs.host())",
    ]) need("runtime", runtime, marker);
  }
  need("runtime", runtime, "ctx.data_opt::<Option<List>>()");
  need("Product catalog", s.productCatalog, "selected_product_storefront_list_port(ctx)");
  need("HTTP", http, 'MissingHostDependency("ProductCatalogCommandPort")');
  need("HTTP", http, "shared_get::<Option<std::sync::Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>>()");
  need("checkout", s.checkout, "crate::graphql_runtime::selected_product_read_from_host(");
  need("checkoutCatalog", s.checkoutCatalog, "channel_visibility::is_metadata_visible_for_public_channel");
  forbid("checkoutCatalog", s.checkoutCatalog, "rustok_product::");
  need("journal", s.journal, "legacy_checkout.selected_product_catalog_read_port()");
  need("journal", s.journal, "legacy_checkout.selected_inventory_reservation_port()");
  need("journal", s.journal, "let reservation_port = self.inventory_reservation_identity_port.clone()");
  forbid("journal", s.journal.split("#[cfg(test)]")[0], "InventoryCheckoutRuntime::in_process");
  need("parser", s.parser, "pub trait StorefrontProductListQueryInputExt");
  need("parser", s.parser, "pub trait AdminProductListQueryInputExt");
  need("media", s.media, "use rustok_product_ports::{ StorefrontCategoryOption, media_presentation::{");
  need("host", s.host, "host.shared_get::<Option<T>>()");
  need("host", s.host, ".or_else(|| host.shared_get::<T>().map(Some))");
  need("host", s.host, ".or_else(|| server.shared_get::<Option<T>>())");
  need("host", s.host, ".unwrap_or_else(|| server.shared_get::<T>().or(fallback))");
  need("host", s.host, "if !selected { return None; }");
  return failures;
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const failures = verifyCommerceProductCatalogBoundary(readSources());
  if (failures.length) { console.error(failures.join("\n")); process.exitCode = 1; }
  else console.log("Commerce Product catalog boundary passed; native Inventory transaction coupling is tracked separately.");
}
