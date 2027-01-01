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
  httpPatch: c + "src/controllers/store/carts/shipping_owner_reads.rs",
  cartOwner: "crates/modules/rustok-cart/src/services/cart/context.rs",
  channel: "crates/modules/rustok-channel/ports/src/locale_policy.rs",
  cart: c + "src/graphql/mutations/cart.rs",
  checkout: c + "src/graphql/mutations/checkout.rs",
  query: c + "src/graphql/query.rs",
  journal: c + "src/storefront_staged_checkout_runtime.rs",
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
  need("context", "channel_locales: Option<SharedChannelLocalePolicyPort>");
  need("context", "self.channel_locales.as_deref().ok_or_else(");
  need("context", "selected.read_locale_policy(context, channel_id)");
  need("context", "tokio::time::timeout(STORE_CONTEXT_PORT_TIMEOUT, selected.read_locale_policy(context, channel_id),");
  need("context", ".authoring_locale_for(tenant_id, channel_id, channel_slug, requested.as_ref())");
  need("context", "requested.is_none().then_some(proof.configuration.revision)");
  need("channel", "self.verify_scope(tenant, channel, slug)?");
  need("channel", "if !self.is_active");
  need("channel", "if !policy.locales.contains(locale)");
  need("host", "type ChannelLocales = rustok_channel_ports::SharedChannelLocalePolicyPort");
  forbid("host", "map(rustok_tenant::ports::storefront_languages)");
  need("runtime", "host.shared_get::<Option<SharedChannelLocalePolicyPort>>()");
  need("runtime", "return data.channel_locales.clone()");
  need("runtime", "return channel_locales_from_host(inputs.host())");
  need("runtime", "ctx.data_opt::<Option<SharedChannelLocalePolicyPort>>()");
  need("runtime", "channel_locales: channel_locales_from_host(inputs.host())");
  need("host", "shared_get::<Option<TenantBinding>>()");
  need("host", "extensions.insert(selected_tenant.clone())");
  need("host", "shared_get::<Option<SettingsRead>>()");
  need("http", "channel_locales: crate::graphql_runtime::channel_locales_from_host(runtime)");
  need("httpContext", "StoreContextService::with_selected_ports(languages, region)");
  for (const key of ["cart", "checkout", "query"]) need(key, "selected_channel_locales(ctx)");
  need("plan", "StoreContextService::with_selected_ports(None, region_read_port)");
  need("plan", ".resolve_prepared_checkout_context(tenant_id, cart)");
  need("context", "Prepared Channel Cart lacks its effective locale");
  forbid("plan", "selected_storefront_languages()");
  forbid("staged", "runtime.selected_storefront_languages()");
  forbid("plan", "checkout_tenant_read_failed");
  need("native", "with_channel_locales(crate::graphql_runtime::channel_locales_from_host(host))");
  need("native", "StoreContextService::with_selected_ports(runtime.channel_locales.clone(),");
  need("buyer", "StoreContextService::from_host(&scope.host)");
  need("buyer", "scope.request.channel_id, scope.request.channel_slug.as_deref()");
  need("httpContext", ".unwrap_or_else(|| cart.locale_code.clone())");
  need("httpPatch", ".resolve_cart_patch_context(");
  need("httpPatch", "command.expected_default_locale_revision = revision");
  need("cart", ".resolve_cart_patch_context(");
  need("cart", "command.expected_default_locale_revision = revision");
  need("cartOwner", "proof.configuration.revision == revision");
  need("cartOwner", "Some(&proof.configuration.policy.default_locale)");
  need("context", "cart.channel_id, cart.channel_slug.as_deref()");
  for (const key of ["context","runtime","cart","checkout","query","native","http","httpPatch"]) forbid(key, "StorefrontLanguages");
  need("shop", "ChannelShopRoutes::TenantWithoutChannels if selected.is_none()");
  need("shop", "shared_get::<Option<Settings>>()");
  need("shop", 'settings.settings(tenant_id, "commerce")');
  need("shop", "record.enabled == Some(false)");
  for (const key of ["context", "runtime", "cart", "checkout", "query", "plan", "staged", "native", "shop"]) {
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
