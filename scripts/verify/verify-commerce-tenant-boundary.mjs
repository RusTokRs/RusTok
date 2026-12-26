// Commerce must use the host storefront languages and control-plane settings.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const c = "crates/modules/rustok-commerce/";
export const files = {
  manifest: c + "Cargo.toml",
  ports: "crates/modules/rustok-tenant/ports/Cargo.toml",
  contract: "crates/modules/rustok-tenant/ports/src/lib.rs",
  adapter: "crates/modules/rustok-tenant/src/ports.rs",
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
  need("manifest", "dep:rustok-api");
  forbid("manifest", "rustok-tenant");
  for (const marker of ["sea-orm", "sqlx", "rustok-core", "rustok-tenant ="]) forbid("ports", marker);
  need("contract", "pub trait TenantReadPort");
  need("contract", "pub trait TenantLocalePolicyPort");
  need("contract", "pub struct TenantStorefrontReadBinding");
  need("context", "storefront_languages: Option<StorefrontLanguages>");
  need("context", "self.storefront_languages.as_ref().ok_or_else(");
  need("context", "bounded_language_read(binding.0.read_locale_policy(");
  need("context", "tokio::time::timeout(STORE_CONTEXT_PORT_TIMEOUT * 2, read)");
  need("context", "policy.validate()");
  need("adapter", "impl rustok_api::LocalePolicyPort for StorefrontPolicy");
  need("adapter", "tenant.read_identity_mismatch");
  need("adapter", "tenant.locale_policy_identity_mismatch");
  need("adapter", "if !row.is_active");
  need("host", "map(rustok_tenant::ports::storefront_languages)");
  need("host", "extensions.insert(storefront_languages)");
  need("context", "tenant.locale_policy_duplicate_locale");
  need("context", "tenant.locale_policy_invalid_default");
  need("runtime", "host.shared_get::<Option<StorefrontLanguages>>()");
  need("runtime", "return data.storefront_languages.clone()");
  need("runtime", "return storefront_languages_from_host(inputs.host())");
  need("runtime", "ctx.data_opt::<Option<StorefrontLanguages>>()");
  need("runtime", "storefront_languages: storefront_languages_from_host(inputs.host())");
  need("host", "shared_get::<Option<TenantBinding>>()");
  need("host", "extensions.insert(selected_tenant.clone())");
  need("host", "shared_get::<Option<SettingsRead>>()");
  need("http", "storefront_languages: crate::graphql_runtime::storefront_languages_from_host(runtime)");
  need("httpContext", "StoreContextService::with_selected_ports(languages, region)");
  for (const key of ["cart", "checkout", "query"]) need(key, "selected_storefront_languages(ctx)");
  need("legacy", "StoreContextService::new(storefront_languages, region_read_port)");
  need("journal", "storefront_languages: legacy_checkout.selected_storefront_languages()");
  need("journal", "self.storefront_languages.clone()");
  need("plan", "StoreContextService::with_selected_ports(storefront_languages, region_read_port,)");
  need("staged", "runtime.selected_storefront_languages()");
  need("native", "with_storefront_languages(crate::graphql_runtime::storefront_languages_from_host(host))");
  need("native", "StoreContextService::with_selected_ports(runtime.storefront_languages.clone(),");
  need("buyer", "StoreContextService::from_host(&scope.host)");
  need("shop", "ChannelShopRoutes::TenantWithoutChannels if selected.is_none()");
  need("shop", "shared_get::<Option<Settings>>()");
  need("shop", 'settings.settings(tenant_id, "commerce")');
  need("shop", "record.enabled == Some(false)");
  for (const key of ["context", "runtime", "cart", "checkout", "query", "legacy", "plan", "staged", "native", "shop"]) {
    const production = s[key].split("\n#[cfg(test)]\nmod ")[0];
    for (const marker of ["rustok_tenant::", "rustok_tenant_ports::", "TenantService::new(", "in_process_tenant_storefront_ports(", "with_optional_region_read_port("]) forbid(key, marker, production);
  }
  return failures;
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const failures = verifyCommerceTenantBoundary(readSources());
  if (failures.length) { console.error(failures.join("\n")); process.exitCode = 1; }
  else console.log("Commerce storefront language binding and settings-owner selection passed (source only).");
}
