// Commerce must select the Tenant read/locale pair and control-plane settings.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const c = "crates/modules/rustok-commerce/";
export const files = {
  manifest: c + "Cargo.toml",
  ports: "crates/modules/rustok-tenant/ports/Cargo.toml",
  contract: "crates/modules/rustok-tenant/ports/src/lib.rs",
  context: c + "src/services/context.rs",
  host: "apps/server/src/services/module_event_dispatcher.rs",
  runtime: c + "src/graphql_runtime.rs",
  http: c + "src/controllers/mod.rs",
  httpContext: c + "src/controllers/store/mod.rs",
  cart: c + "src/graphql/mutations/cart.rs",
  checkout: c + "src/graphql/mutations/checkout.rs",
  query: c + "src/graphql/query.rs",
  legacy: c + "src/services/checkout.rs",
  journal: c + "src/services/journaled_checkout.rs",
  plan: c + "src/services/checkout_plan_builder.rs",
  staged: c + "src/storefront_staged_checkout_runtime.rs",
  native: c + "src/storefront_checkout_runtime.rs",
  buyer: "crates/modules/rustok-cart/storefront/src/transport/buyer_native.rs",
  shop: c + "src/storefront_shop_routes.rs",
};
export const readSources = () => Object.fromEntries(Object.entries(files).map(([key, file]) => [key, fs.readFileSync(path.join(root, file), "utf8")]));
const compact = s => s.replace(/\s+/g, "");
export function verifyCommerceTenantBoundary(s) {
  const failures = [];
  const need = (key, marker, value = s[key]) => {
    if (!compact(value).includes(compact(marker))) failures.push(key + ": missing " + marker);
  };
  const forbid = (key, marker, value = s[key]) => {
    if (value.includes(marker)) failures.push(key + ": forbidden " + marker);
  };
  const prod = s.manifest.split("[dev-dependencies]")[0];
  need("manifest", "dep:rustok-tenant-ports", prod);
  for (const marker of ['dep:rustok-tenant"', "rustok-tenant =", "rustok-tenant.workspace"]) forbid("manifest", marker, prod);
  for (const marker of ["sea-orm", "sqlx", "rustok-core", "rustok-tenant ="]) forbid("ports", marker);
  need("contract", "pub trait TenantReadPort");
  need("contract", "pub trait TenantLocalePolicyPort");
  need("contract", "pub struct TenantStorefrontReadBinding");
  need("context", "tenant_read: Option<TenantStorefrontReadBinding>");
  need("context", "self.tenant_read.as_ref().ok_or_else(");
  need("context", "bounded_tenant_read(binding.tenant.read_tenant(");
  need("context", "bounded_tenant_read(binding.locales.read_locale_policy(");
  need("context", "tokio::time::timeout(STORE_CONTEXT_PORT_TIMEOUT, read)");
  need("context", "tenant.locale_policy_duplicate_locale");
  need("context", "tenant.locale_policy_identity_mismatch");
  need("context", "tenant.locale_policy_invalid_default");
  need("runtime", "host.shared_get::<Option<TenantRead>>()");
  need("runtime", "return data.tenant_read.clone()");
  need("runtime", "return selected_tenant_read_from_host(inputs.host())");
  need("runtime", "ctx.data_opt::<Option<TenantRead>>()");
  need("runtime", "tenant_read: selected_tenant_read_from_host(inputs.host())");
  need("host", "shared_get::<Option<TenantBinding>>()");
  need("host", "extensions.insert(selected_tenant.clone())");
  need("host", "shared_get::<Option<SettingsRead>>()");
  need("http", "tenant_read: crate::graphql_runtime::selected_tenant_read_from_host(runtime)");
  need("httpContext", "StoreContextService::with_selected_ports(tenant, region)");
  for (const key of ["cart", "checkout", "query"]) need(key, "selected_tenant_read_port(ctx)");
  need("legacy", "StoreContextService::new(tenant_read, region_read_port)");
  need("journal", "tenant_read: legacy_checkout.selected_tenant_read_binding()");
  need("journal", "self.tenant_read.clone()");
  need("plan", "StoreContextService::with_selected_ports(tenant_read, region_read_port,)");
  need("staged", "runtime.selected_tenant_read_binding()");
  need("native", "with_tenant_read_binding(crate::graphql_runtime::selected_tenant_read_from_host(host))");
  need("native", "StoreContextService::with_selected_ports(runtime.tenant_read.clone(),");
  need("buyer", "StoreContextService::from_host(&scope.host)");
  need("shop", "ChannelShopRoutes::TenantWithoutChannels if selected.is_none()");
  need("shop", "shared_get::<Option<Settings>>()");
  need("shop", 'settings.settings(tenant_id, "commerce")');
  need("shop", "record.enabled == Some(false)");
  for (const key of ["context", "runtime", "cart", "checkout", "query", "legacy", "plan", "staged", "native", "shop"]) {
    const production = s[key].split("\n#[cfg(test)]\nmod ")[0];
    for (const marker of ["rustok_tenant::", "TenantService::new(", "in_process_tenant_storefront_ports(", "with_optional_region_read_port("]) forbid(key, marker, production);
  }
  return failures;
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const failures = verifyCommerceTenantBoundary(readSources());
  if (failures.length) { console.error(failures.join("\n")); process.exitCode = 1; }
  else console.log("Commerce Tenant portable binding and settings-owner selection passed (source only).");
}
