#!/usr/bin/env node

import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { containsMarker } from "./lib/source-text.mjs";
import { rustFunctionBody, verifyCartPricedWriteContext } from "./verify-cart-priced-write-context.mjs";

const root =
  process.env.RUSTOK_VERIFY_REPO_ROOT?.trim() ||
  path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (file) => readFileSync(path.join(root, file), "utf8");
const safe = read(
  "crates/modules/rustok-cart/storefront/src/transport/native_server_adapter_ssr.rs",
);
const buyer = read(
  "crates/modules/rustok-cart/storefront/src/transport/buyer_native.rs",
);
const common = read(
  "crates/modules/rustok-cart/storefront/src/transport/native_server_adapter.rs",
);
const routing = read(
  "crates/modules/rustok-cart/storefront/src/transport/mod.rs",
);
const mapping = read(
  "crates/modules/rustok-cart/storefront/src/transport/native_server_mapping.rs",
);
const commerceWorkflow = read("crates/modules/rustok-commerce/src/storefront_cart_runtime.rs");
const commerceShipping = read("crates/modules/rustok-commerce/src/storefront_shipping.rs");
const serverComposition = read("apps/server/src/services/module_event_dispatcher.rs");

const evidence = JSON.parse(
  read(
    "crates/modules/rustok-cart/contracts/evidence/storefront-native-error-safety-source.json",
  ),
);
const failures = [];
const require = (source, marker, label) => {
  if (!containsMarker(source, marker))
    failures.push(`${label}: missing ${marker}`);
};
const forbid = (source, marker, label) => {
  if (containsMarker(source, marker))
    failures.push(`${label}: forbidden ${marker}`);
};

const customerIdentity = read("crates/modules/rustok-commerce/src/storefront_customer.rs");
require(buyer, "resolve_storefront_customer_id(", "native buyer verifies selected Customer before Cart");
require(buyer, "auth.0.as_ref()", "native buyer carries the authenticated actor");
require(customerIdentity, "host.shared_get::<Arc<dyn CustomerReadPort>>()", "shared Customer owner selected by host");
require(customerIdentity, "Err(error) if customer_identity_missing(&error) => Ok(None)", "only confirmed identity absence is optional");
forbid(safe, "CustomerService::new(", "no local Customer bypass in native Cart");
forbid(rustFunctionBody(safe, "resolve_storefront_customer_id") ?? "", "db_clone()", "no native Cart customer database fallback");

for (const marker of [
  "mod native_server_adapter;",
  "mod native_server_adapter_ssr;",
  "mod native_server_mapping;",
])
  require(routing, marker, "one selected native contract");
for (const endpoint of [
  "cart/storefront-data",
  "cart/decrement-line-item",
  "cart/remove-line-item",
])
  require(common, `endpoint = "${endpoint}"`, "preserved endpoint");
for (const marker of [
  "fn context_extraction_error<E>",
  "fn tenant_context_error<E>",
  "fn auth_context_error<E>",
  "fn cart_input_error",
  "fn customer_error",
  "std::any::type_name::<E>()",
  "std::any::type_name_of_val(&error)",
  "rustok_commerce::resolve_host_storefront_customer_id(host, tenant_id, request_context, auth)",
  "Customer information is temporarily unavailable",
  "Invalid cart selection",
  "Invalid cart line item selection",
])
  require(safe, marker, "existing safe context/input/customer projection");
for (const marker of [
  "CartService::new(",
  "fn cart_error(",
  "fn pricing_error(",
  "fn missing_variant_error(",
  "ServerFnError::new(error.message)",
  "ServerFnError::new(format!(",
  "error = ?error",
  "error = %error",
])
  forbid(safe, marker, "no old raw owner bypass/payload mapper");
require(buyer, "fn selected_cart_workflow(", "Cart commands share selected workflow");
require(buyer, "cart.selected_owner_unavailable", "missing selected owner has a static error");
for (const marker of ["ProductCatalogReadRuntime::in_process", "in_process_pricing_read_port(", "in_process_inventory_reservation_port("]) {
  forbid(buyer + safe, marker, "no local Product/Pricing/Inventory bypass");
}
for (const marker of [
  "pub(super) fn port_error",
  "kind = ?error.kind",
  "retryable = error.retryable",
  "code_length = error.code.len()",
  "tracing::error!",
  "tracing::warn!",
  "Cart operation could not be confirmed. Inspect the cart before trying again.",
])
  require(buyer, marker, "canonical native owner failure");
const ownerFailure =
  buyer.split("pub(super) fn port_error")[1]?.split("#[cfg")[0] ?? "";
for (const marker of [
  "ServerFnError::new(error.message)",
  "ServerFnError::new(error.to_string())",
  "error = ?error",
  "error = %error",
])
  forbid(ownerFailure, marker, "no owner payload public/log forwarding");
require(buyer, "context.claims.extend(auth.scopes.iter().cloned())", "admitted caller scopes");
require(buyer, "scope.request.correlation_id.clone()", "actual correlation");
require(buyer, "scope.request.locale.clone()", "actual locale");
require(buyer, "request.user_id.is_some_and", "principal agreement");
const selectCart = rustFunctionBody(buyer, "selected_cart_storefront_port");
for (const marker of ["shared_get::<Option<std::sync::Arc<dyn rustok_cart::CartStorefrontPort>>>()", "shared_get::<std::sync::Arc<dyn rustok_cart::CartStorefrontPort>>()",
  "PortError::unavailable(", '"cart.storefront_provider_missing"']) {
  require(selectCart, marker, "host-selected Cart port");
}
const nativeOwnerCalls = [
  [safe, "storefront_cart_native"],
  [safe, "storefront_cart_decrement_line_item"],
  [safe, "storefront_cart_remove_line_item"],
  [buyer, "storefront_cart_create_native"],
  [buyer, "storefront_cart_add_variant_native"],
];
for (const [source, name] of nativeOwnerCalls) {
  const body = rustFunctionBody(source, name);
  require(body, "selected_cart_storefront_port(&scope.host)", `${name}: selected owner provider`);
  forbid(body, "in_process_cart_storefront_port(", `${name}: no implicit owner fallback`);
}
forbid(selectCart, "in_process_cart_storefront_port(", "Cart selection has no implicit fallback");
const composition = rustFunctionBody(serverComposition, "materialize_prepared_runtime_extensions_with_host_providers");
for (const marker of ['#[cfg(feature = "mod-cart")]', 'registry.contains("cart")',
  'get::<Option<Storefront>>()',
  'shared_get::<Option<Storefront>>()',
  'ShippingOptionReadBinding', '.contains("fulfillment")',
  'CartShippingRuntime::new(binding.storefront.clone())',
  'shipping.storefront_port(db.clone())',
  'extensions.insert(storefront.clone());']) {
  require(composition, marker, "server-selected Cart provider registration");
}

// Cart's embedded test fixtures may use a real owner, but production Cart must
// not reconstruct Fulfillment or acquire its native runtime dependency again.
const cartManifest = read("crates/modules/rustok-cart/Cargo.toml");
const cartNormalManifest = cartManifest.split("[dev-dependencies]")[0];
require(cartNormalManifest, '"dep:rustok-fulfillment-ports"', "Cart consumes the public Fulfillment contract");
for (const marker of ['"dep:rustok-fulfillment"', "rustok-fulfillment =", "rustok-fulfillment.workspace"])
  forbid(cartNormalManifest, marker, "Cart has no native Fulfillment runtime dependency");
const shippingRuntime = read("crates/modules/rustok-cart/src/shipping_runtime.rs");
require(shippingRuntime, "Self::new(Arc::new(UnavailableShippingOptionReader))", "missing Cart shipping selection stays unavailable");
for (const file of ["shipping_runtime.rs", "services/cart.rs", "services/marketplace_snapshot.rs"])
  forbid(read(`crates/modules/rustok-cart/src/${file}`), "in_process_shipping_option_read_port(", "Cart cannot instantiate a native Fulfillment reader");

require(cartNormalManifest, '"dep:rustok-region-ports"', "Cart consumes the portable Region projection");
for (const marker of ['"dep:rustok-region"', "rustok-region =", "rustok-region.workspace"])
  forbid(cartNormalManifest, marker, "Cart has no native Region runtime dependency");
const cartTax = read("crates/modules/rustok-cart/src/services/cart/helpers.rs");
require(cartTax, "region_tax_policy.read_in(", "Cart reads Region via selected caller transaction adapter");
forbid(cartTax, "RegionService::read_tax_policy_in_tx(", "Cart cannot invoke Region owner runtime directly");
require(composition, 'registry.contains("region")', "Region owner must be installed before native Cart binding");
require(composition, "with_region_tax_policy(region)", "selected Region tax policy reaches all Cart factories");
require(buyer, "StoreContextService::from_host(&scope.host)", "native Cart create selects the canonical StoreContext workflow");
require(read("crates/modules/rustok-commerce/src/services/context.rs"), "selected_region_read_from_host(host)", "StoreContext selects authoritative Region read contract");
forbid(buyer, "rustok_region::RegionService::new(", "native Cart cannot construct Region owner");

require(cartNormalManifest, '"dep:rustok-tax-ports"', "Cart consumes the portable Tax contract");
for (const marker of ['"dep:rustok-tax"', "rustok-tax =", "rustok-tax.workspace"])
  forbid(cartNormalManifest, marker, "Cart has no native Tax runtime dependency");
const cartService = read("crates/modules/rustok-cart/src/services/cart.rs");
require(cartService, "CartShippingRuntime::default().tax_calculation_port()", "unbound Cart Tax stays unavailable");
require(shippingRuntime, "cart.tax_unavailable", "no implicit Tax provider");
require(composition, 'registry.contains("tax")', "Tax owner must be installed before provider selection");
require(composition, "shipping.with_tax_calculation_port(tax)", "host Tax selection reaches Cart factories");
require(cartTax, "rustok_tax_ports::validate_calculation_request(", "Cart admits the request before selected Tax calculation");
require(cartTax, "rustok_tax_ports::validate_calculation_result(", "Cart validates selected Tax result before adoption");
require(cartTax, "cart.tax_timeout", "selected Tax calculation has bounded wait");
for (const file of ["shipping_runtime.rs", "services/cart.rs", "services/cart/helpers.rs", "services/marketplace_snapshot.rs"])
  forbid(read(`crates/modules/rustok-cart/src/${file}`), "in_process_tax_calculation_port(", "Cart cannot instantiate native Tax");

require(safe, ".update_line_item_quantity(", "shared cross-owner workflow");
require(safe, "CartStorefrontRemoveLineItemRequest", "fenced remove");
require(safe, "CartPricingContextGuard::capture_removal(&cart,", "original observed basis");
const nativeRead =
  safe.split("async fn storefront_cart_native(")[1]?.split("async fn storefront_cart_decrement_line_item(")[0] ?? "";
require(nativeRead, "enrich_native_cart_shipping(", "native read composes delivery groups");
const admitted = nativeRead.indexOf("cart.customer_id != scope.customer_id");
const enrich = nativeRead.indexOf("enrich_native_cart_shipping(");
if (!(admitted >= 0 && admitted < enrich && enrich < nativeRead.indexOf("map_native_cart("))) {
  failures.push("native Cart access must be verified before delivery options and DTO mapping");
}
require(buyer, ".add_line_item_with_shipping_response(", "native addition returns delivery options");
const nativeAdd =
  commerceWorkflow.split("async fn add_line_item_with_shipping_response(")[1]
    ?.split("async fn prepare_add_line_item(")[0] ?? "";
const shippingRead = nativeAdd.indexOf("read_native_cart_shipping_options(");
const physicalWrite = nativeAdd.indexOf("let updated = self.commit_add_line_item(");
if (!(shippingRead >= 0 && shippingRead < physicalWrite)) {
  failures.push("native add must ask for shipping options before writing a physical cart line");
}
const selectedShipping =
  commerceShipping.split("async fn read_native_cart_shipping_options(")[1]
    ?.split("async fn enrich_cart_delivery_groups_typed(")[0] ?? "";
for (const marker of ["selected_channel_admission_from_host(host)", "resolve_cart_channel_with_port(",
  "selected_shipping_option_read_from_host(host)", "context.channel = channel.clone()", ".list_shipping_option_projections("]) {
  require(selectedShipping, marker, "host-selected Cart shipping observation");
}
for (const marker of ["FulfillmentService::new(", "in_process_shipping_option_read_port("]) {
  forbid(selectedShipping, marker, "no implicit native Fulfillment fallback");
}
require(mapping, "pub(super) fn map_native_cart", "cart projection preserved");
require(mapping, "StorefrontCartShippingOption", "shipping DTO preserved");
forbid(
  mapping,
  "fn storefront_cart_pricing_update",
  "no unused duplicate price mapper",
);
forbid(mapping, "base_unit_price -", "no duplicate discount math");
forbid(
  safe,
  "verify_current_guest_cart_access(&cart.metadata)",
  "do not authorize sanitized guest projection",
);

if (evidence.status !== "storefront_native_error_safety_source_unvalidated")
  failures.push("native evidence must remain source-only/unvalidated");
for (const [key, expected] of Object.entries({
  guarded_owner_reads_and_writes: true,
  original_quantity_observation_preserved: true,
  shared_commerce_quantity_workflow: true,
  guest_projection_not_reauthorized_after_sanitization: true,
  owner_payload_public: false,
  tests_executed: false,
  runtime_execution_proven: false,
}))
  if (evidence.assertions?.[key] !== expected)
    failures.push(`native evidence ${key} must be ${expected}`);
failures.push(...verifyCartPricedWriteContext({ root }).failures);
if (failures.length) {
  console.error(
    `Cart storefront native error-safety verification failed:\n${failures.join("\n")}`,
  );
  process.exitCode = 1;
} else
  console.log(
    "Cart native source safety passed: guarded reads/adoption, one quantity workflow, static owner errors and bounded diagnostics; tests/runtime remain unrun.",
  );
