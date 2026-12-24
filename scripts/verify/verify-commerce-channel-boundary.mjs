// Commerce Channel boundary: consumers select published capabilities, not runtime owners.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
export const files = {
  manifest: "crates/modules/rustok-commerce/Cargo.toml",
  ports: "crates/modules/rustok-channel/ports/Cargo.toml",
  routes: "crates/modules/rustok-channel/ports/src/shop_routes.rs",
  ownerRoutes: "crates/modules/rustok-channel/src/homepage_web_routing.rs",
  tenantPolicy: "crates/libs/rustok-core/src/tenant_validation.rs",
  runtime: "crates/modules/rustok-commerce/src/graphql_runtime.rs",
  http: "crates/modules/rustok-commerce/src/controllers/mod.rs",
  channel: "crates/modules/rustok-commerce/src/storefront_channel.rs",
  shop: "crates/modules/rustok-commerce/src/storefront_shop_routes.rs",
  checkout: "crates/modules/rustok-commerce/src/services/checkout.rs",
  journal: "crates/modules/rustok-commerce/src/services/journaled_checkout.rs",
  inventory: "crates/modules/rustok-commerce/src/services/checkout_inventory_reservation_executor.rs",
  order: "crates/modules/rustok-commerce/src/services/checkout_order_creation.rs",
  plan: "crates/modules/rustok-commerce/src/services/checkout_plan_builder.rs",
  native: "crates/modules/rustok-commerce/src/storefront_checkout_runtime.rs",
  host: "apps/server/src/services/mod.rs",
  pricingHost: "apps/server/src/services/commerce_provider_runtime.rs",
  dispatch: "apps/server/src/services/module_event_dispatcher.rs",
  blogSeo: "crates/modules/rustok-blog/src/integrations/seo_targets.rs",
  searchAudience: "crates/modules/rustok-search/src/publication_audience.rs",
};
export const readSources = () => Object.fromEntries(Object.entries(files).map(([key, file])=>[key,fs.readFileSync(path.join(root,file),"utf8")]));
const compact = text => text.replace(/\s+/g,"");
export function verifyCommerceChannelBoundary(s) {
  const failures=[];
  const need=(key,marker,src=s[key])=>{if(!compact(src).includes(compact(marker))) failures.push(`${key}: missing ${marker}`);};
  const forbid=(key,marker,src=s[key])=>{if(src.includes(marker)) failures.push(`${key}: forbidden ${marker}`);};
  const normal=s.manifest.split("[dev-dependencies]")[0];
  need("manifest","dep:rustok-channel-ports",normal);
  for(const m of ['dep:rustok-channel"', 'rustok-channel =','rustok-channel.workspace']) forbid("manifest",m,normal);
  // The API-owned pure policy and compatibility alias cannot drag Core into ports.
  forbid("ports","rustok-core");
  need("routes","rustok_api::tenant_slug::validate_tenant_slug(candidate)");
  need("tenantPolicy","rustok_api::tenant_slug::validate_tenant_slug(raw)");
  need("ownerRoutes","pub use rustok_channel_ports::{");
  forbid("shop","rustok_channel::");
  need("shop","host.shared_get::<Option<ShopRoutesRead>>()");
  need("shop","tokio::time::timeout(");
  need("shop","rows.len() != expected.len()");
  need("shop","normalize_shop_segment(&row.segment, locales)");
  for (const key of ["checkout","journal","inventory","order","plan","native"]) {
    forbid(key,"rustok_channel::",s[key].split("\n#[cfg(test)]\n")[0]);
  }
  for (const key of ["inventory","order","plan","native","checkout"]) need(key,"stored_channel_admission: None");
  need("checkout","self.stored_channel_admission.as_deref()");
  need("checkout","if !context_is_current || self.stored_channel_admission.is_none()");
  need("journal","legacy_checkout.selected_stored_channel_admission()");
  need("journal","with_stored_channel_admission(self.stored_channel_admission.clone())");
  need("channel","host.shared_get::<Option<ActiveChannelRead>>()");
  need("runtime","return data.stored_channel_admission.clone()");
  need("runtime","ctx.data_opt::<Option<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>>()");
  need("runtime","selected_product_command_from_host(inputs.host())");
  need("native","with_host_stored_channel_admission(Some(host))");
  need("http","stored_channel_admission: crate::storefront_channel::selected_channel_admission_from_host(runtime)");
  need("host","shared_get::<Option<Active>>()");
  need("host","shared_get::<Option<ShopRoutes>>()");
  need("blogSeo","get::<Option<Active>>()");
  need("searchAudience","get::<Option<Active>>()");
  need("dispatch","Some(active) => runtime.with_active_selection(active)");
  need("pricingHost","host.shared_get::<Option<Active>>()");
  return failures;
}
if(process.argv[1] && path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
 const failures=verifyCommerceChannelBoundary(readSources());
 if(failures.length){console.error(failures.join("\n"));process.exitCode=1;}else console.log("Commerce Channel contract boundary passed (source only).");
}
