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
  restCheckout: "crates/modules/rustok-commerce/src/controllers/store/checkout.rs",
  planner: "crates/modules/rustok-commerce/src/services/checkout_plan_builder.rs",
  promotion: "crates/modules/rustok-commerce/src/cart_promotion_runtime.rs",
  promotionGraphql: "crates/modules/rustok-commerce/src/graphql/mutations/pricing.rs",
  promotionSsr: "crates/modules/rustok-commerce/admin/src/transport/native_server_adapter_ssr.rs",
  query: "crates/modules/rustok-commerce/src/graphql/query.rs",
  cart: "crates/modules/rustok-commerce/src/graphql/mutations/cart.rs",
  checkout: "crates/modules/rustok-commerce/src/graphql/mutations/checkout.rs",
  context: "crates/modules/rustok-commerce/src/services/context.rs",
  journal: "crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs",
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
  const detached = between(source.runtime, "fn selected_cart_promotion_from_context(", "/// Host-selected fulfillment lifecycle");
  need("detached", "ctx.data_opt::<Option<SelectedCartPromotion>>()", detached);
  for (const marker of ["rustok_cart::", "rustok_tax::", "rustok_region::", "native_cart_region_tax_policy()", "in_process_tax_calculation_port("])
    forbid("detached", marker, detached);
  forbid("manifest", 'dep:rustok-cart"', production);
  forbid("manifest", "rustok-cart =", production);
  need("manifest", "rustok-cart.workspace = true", source.manifest.split("[dev-dependencies]")[1]);
  need("runtime", "host.shared_get::<Option<SelectedCartStorefront>>()");
  need("dispatch", "shared_get::<Option<Storefront>>()");
  need("runtime", "host.shared_get::<Option<SelectedCartPromotion>>()");
  need("dispatch", "shared_get::<Option<Promotion>>()");
  need("dispatch", "extensions.insert(promotion);");
  need("promotionGraphql", "selected_cart_promotion_from_context(ctx)");
  need("promotionSsr", "selected_cart_promotion_from_host(app_ctx)");
  need("promotion", "validate_cart_promotion_preview(tenant, &request, &preview)");
  need("promotion", "validate_cart_promotion_result(tenant, &request, &cart)");
  need("promotion", "error.retryable = false");
  for (const key of ["promotion", "promotionGraphql", "promotionSsr"]) {
    forbid(key, "rustok_cart::", source[key].split("\n#[cfg(test)]\n")[0]);
    forbid(key, "cart_shipping_runtime", source[key].split("\n#[cfg(test)]\n")[0]);
  }
  need("runtime", "host.shared_get::<Option<RegionRead>>().unwrap_or_else(|| host.shared_get::<RegionRead>())");
  need("runtime", "return data.region_read_port.clone();");
  need("runtime", "ctx.data_opt::<Option<RegionRead>>()");
  need("runtime", "ctx.data_opt::<Option<PricingRead>>()");
  for (const key of ["query", "cart", "checkout"]) need(key, "selected_region_read_port(ctx)");
  need("http", "region_read_port: crate::graphql_runtime::selected_region_read_from_host(runtime)");
  need("context", "tokio::time::timeout(STORE_CONTEXT_PORT_TIMEOUT, read)");
  need("context", "bounded_region_read(port.read_region(");
  need("query", "bounded_region_read(");
  need("journal", "runtime.selected_region_read_port()");
  need("journal", "runtime.selected_region_read_port()");
  for (const key of ["journal", "native", "query", "cart", "checkout", "context"])
    for (const marker of ["rustok_region::", "rustok_tax::", "RegionService::new("]) forbid(key, marker, source[key].split("\n#[cfg(test)]\n")[0]);
  need("native", "selected_shipping_option_read_from_host(host)");
  need("native", "selected_checkout_cart_admission_from_host(host)");
  need("checkout", "shipping_option_read_runtime_from_context(ctx)");
  need("restCheckout", "runtime.shipping_option_read_port()");
  need("planner", "shipping_option_read_port: Arc<dyn ShippingOptionReadPort>");
  forbid("planner", "rustok_cart::");
  forbid("http", "cart_shipping_runtime:", source.http);
  need("journal", "runtime.selected_shipping_option_read_port()");
  for (const key of ["native", "checkout", "restCheckout", "journal"])
    forbid(key, "cart_shipping_runtime", source[key].split("\n#[cfg(test)]\n")[0]);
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
