// Native Commerce Region/Tax boundary: public contract imports and explicit selection.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
export const files = {
  manifest: "crates/modules/rustok-commerce/Cargo.toml",
  regionPorts: "crates/modules/rustok-region/ports/Cargo.toml",
  taxPorts: "crates/modules/rustok-tax/ports/Cargo.toml",
  runtime: "crates/modules/rustok-commerce/src/graphql_runtime.rs",
  http: "crates/modules/rustok-commerce/src/controllers/mod.rs",
  query: "crates/modules/rustok-commerce/src/graphql/query.rs",
  cart: "crates/modules/rustok-commerce/src/graphql/mutations/cart.rs",
  checkout: "crates/modules/rustok-commerce/src/graphql/mutations/checkout.rs",
  context: "crates/modules/rustok-commerce/src/services/context.rs",
  journal: "crates/modules/rustok-commerce/src/services/journaled_checkout.rs",
  native: "crates/modules/rustok-commerce/src/storefront_checkout_runtime.rs",
  host: "apps/server/src/services/commerce_provider_runtime.rs",
  dispatch: "apps/server/src/services/module_event_dispatcher.rs",
  fulfillment: "crates/modules/rustok-fulfillment/storefront/src/transport/native_server_adapter/server_functions.rs",
};
export const readSources = () => Object.fromEntries(Object.entries(files).map(([key, file]) => [key, fs.readFileSync(path.join(root,file),"utf8")]));
const compact = text => text.replace(/\s+/g,"");
const between = (text, start, end) => {
  const i = text.indexOf(start);
  const j = text.indexOf(end, i + start.length);
  return i >= 0 && j > i ? text.slice(i, j) : "";
};

export function verifyCommerceRegionTaxBoundary(source) {
  const problems = [];
  const need = (key, marker, value = source[key]) => {
    if (!compact(value).includes(compact(marker))) problems.push(`${key}: missing ${marker}`);
  };
  const forbid = (key, marker, value = source[key]) => {
    if (value.includes(marker)) problems.push(`${key}: forbidden ${marker}`);
  };
  const production = source.manifest.split("[dev-dependencies]")[0];
  for (const owner of ["region", "tax"]) {
    need("manifest", `dep:rustok-${owner}-ports`, production);
    for (const marker of [`dep:rustok-${owner}"`, `rustok-${owner} =`, `rustok-${owner}.workspace`])
      forbid("manifest", marker, production);
  }
  for (const key of ["regionPorts", "taxPorts"]) {
    for (const marker of ["sea-orm", "sqlx", "rustok-core", "rustok-region =", "rustok-tax ="]) forbid(key, marker);
  }
  const detached = between(source.runtime, "fn cart_shipping_runtime_from_graphql_context(", "/// Host-selected fulfillment lifecycle");
  need("detached", "ctx.data_opt::<rustok_cart::CartShippingRuntime>()", detached);
  for (const marker of ["rustok_tax::", "rustok_region::", "native_cart_region_tax_policy()", "in_process_tax_calculation_port("])
    forbid("detached", marker, detached);
  need("runtime", "host.shared_get::<Option<RegionRead>>().unwrap_or_else(|| host.shared_get::<RegionRead>())");
  need("runtime", "return data.region_read_port.clone();");
  need("runtime", "ctx.data_opt::<Option<RegionRead>>()");
  need("runtime", "detached_pricing_channel_runtime(ctx), selected_region_read_port(ctx),");
  for (const key of ["query", "cart", "checkout"]) need(key, "selected_region_read_port(ctx)");
  need("http", "region_read_port: crate::graphql_runtime::selected_region_read_from_host(runtime)");
  need("context", "tokio::time::timeout(STORE_CONTEXT_PORT_TIMEOUT, read)");
  need("context", "bounded_region_read(port.read_region(");
  need("query", "bounded_region_read(");
  need("journal", "region_read_port: legacy_checkout.selected_region_read_port()");
  need("journal", "self.region_read_port.clone()");
  for (const key of ["journal", "native", "query", "cart", "checkout", "context"])
    for (const marker of ["rustok_region::", "rustok_tax::", "RegionService::new("]) forbid(key, marker, source[key].split("\n#[cfg(test)]\n")[0]);
  need("native", "cart_shipping_runtime_from_host(host)");
  need("native", "selected_region_read_from_host(host)");
  need("fulfillment", "from_host_shipping_option_reader(");
  forbid("fulfillment", "StorefrontCheckoutRuntime::with_shipping_option_read_port(");
  need("dispatch", "runtime_ctx.shared_get::<Option<Tax>>()");
  need("dispatch", "shared_get::<Option<Region>>()");
  need("dispatch", "extensions.get::<Option<Arc<dyn rustok_tax_ports::TaxCalculationPort>>>()");
  need("host", "host.shared_get::<Option<Region>>()");
  need("host", "with_shared_value(selected.clone())");
  need("host", "host.shared_get::<Option<rustok_pricing::PricingRegionReadPort>>()");
  return problems;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const problems = verifyCommerceRegionTaxBoundary(readSources());
  if (problems.length) { console.error(problems.join("\n")); process.exitCode = 1; }
  else console.log("Commerce Region/Tax contract boundary passed (source only).");
}
