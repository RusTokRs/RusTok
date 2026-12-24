// Commerce selects independent Pricing contracts. Owner construction belongs in composition roots.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const commerce = "crates/modules/rustok-commerce/";
export const files = {
  manifest: commerce + "Cargo.toml",
  runtime: commerce + "src/graphql_runtime.rs",
  http: commerce + "src/controllers/mod.rs",
  query: commerce + "src/graphql/query.rs",
  queryShim: commerce + "src/graphql/safe_query/source/rustok_pricing_shim.rs",
  cart: commerce + "src/graphql/mutations/cart.rs",
  checkout: commerce + "src/graphql/mutations/checkout.rs",
  mutation: commerce + "src/graphql/mutations/pricing.rs",
  ports: "crates/modules/rustok-pricing/ports/Cargo.toml",
};
export const readSources = () => Object.fromEntries(Object.entries(files).map(
  ([key, file]) => [key, fs.readFileSync(path.join(root, file), "utf8")]
));
const compact = value => value.replace(/\s+/g, "");
function between(source, start, end) {
  const from = source.indexOf(start);
  const to = source.indexOf(end, from + start.length);
  return from < 0 || to < 0 ? "" : source.slice(from, to);
}
export function verifyCommercePricingBoundary(s) {
  const failures = [];
  const need = (label, text, marker) => {
    if (!compact(text).includes(compact(marker))) failures.push(label + ": missing " + marker);
  };
  const forbid = (label, text, marker) => {
    if (text.includes(marker)) failures.push(label + ": forbidden " + marker);
  };
  const prod = s.manifest.split("[dev-dependencies]")[0];
  need("manifest", prod, "dep:rustok-pricing-ports");
  for (const marker of ['dep:rustok-pricing"', "rustok-pricing =", "rustok-pricing.workspace"]) {
    forbid("manifest", prod, marker);
  }
  for (const marker of ["sea-orm", "sqlx", "rustok-core", "rustok-pricing ="]) {
    forbid("portable Pricing", s.ports, marker);
  }
  // Only known, explicitly cfg(test) helpers may call the owner factories.
  const testHelper = between(s.runtime, "#[cfg(test)]\npub(crate) fn native_pricing_channel_runtime(", "type RelationsRead");
  const runtime = s.runtime.split("\n#[cfg(test)]\nmod product_port_selection_tests")[0].replace(testHelper, "");
  const testHttp = between(s.http, "#[cfg(test)]\n    pub fn in_process(", "    /// Replaces the stock owner");
  const http = s.http.replace(testHttp, "");
  for (const [key, source] of [["runtime", runtime], ["http", http], ["queryShim", s.queryShim], ["mutation", s.mutation]]) {
    for (const marker of ["rustok_pricing::in_process_", "PricingService::new(", "in_process_product_pricing_port(", "in_process_pricing_read_port(", "in_process_pricing_write_port("]) {
      forbid(key, source, marker);
    }
  }
  const read = between(runtime, "fn selected_pricing_read_port(", "fn selected_inventory_availability_port(");
  const write = between(runtime, "fn selected_pricing_write_port(", "fn selected_inventory_availability_from_host(");
  for (const [label, body, alias, field, selected] of [
    ["read", read, "PricingRead", "pricing_read_port", "selected_pricing_read_from_host"],
    ["write", write, "PricingWrite", "pricing_write_port", "selected_pricing_write_from_host"],
  ]) {
    need(label, body, "return data." + field + ".clone()");
    need(label, body, "return " + selected + "(inputs.host())");
    need(label, body, "ctx.data_opt::<Option<" + alias + ">>()");
    need(label, body, "unwrap_or_else(|| ctx.data_opt::<" + alias + ">().cloned())");
    for (const marker of ["DatabaseConnection", "TransactionalEventBus", "in_process", "detached_product_catalog_read_runtime"]) forbid(label, body, marker);
  }
  for (const [label, body, port, selected] of [
    ["Product read", between(runtime, "fn selected_product_catalog_read_port(", "fn selected_product_schema_read_port("), "ProductCatalogReadPort", "selected_product_read_from_host"],
    ["Product command", between(runtime, "fn selected_product_command_port(", "fn selected_product_schema_write_port("), "ProductCatalogCommandPort", "selected_product_command_from_host"],
  ]) {
    need(label, body, "ctx.data_opt::<Option<Arc<dyn rustok_product_ports::" + port + ">>>()");
    need(label, body, "return " + selected + "(inputs.host())");
    forbid(label, body, "in_process");
  }
  for (const marker of ["detached_product_pricing_port", "detached_product_catalog_read_runtime", "detached_product_command_runtime"]) forbid("Product composition", runtime, marker);
  for (const key of ["cart", "checkout", "mutation"]) need(key, s[key], "selected_pricing_read_port(ctx)");
  need("mutation", s.mutation, "selected_pricing_write_port(ctx)");
  need("query", s.query, "selected_pricing_query_port(ctx)");
  need("queryShim", s.queryShim, "selected_pricing_read_port(ctx)");
  need("HTTP", http, "pricing_read_port: crate::graphql_runtime::selected_pricing_read_from_host(runtime)");
  return failures;
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const failures = verifyCommercePricingBoundary(readSources());
  if (failures.length) {
    console.error(failures.join("\n"));
    process.exitCode = 1;
  } else {
    console.log("Commerce Pricing public contract selection passed (source only).");
  }
}
