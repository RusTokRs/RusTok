#!/usr/bin/env node
// RusTok fulfillment storefront FFA boundary guardrails.
// Fast source-level checks for module-owned shipping selection UI/core ownership.

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import "./verify-fulfillment-storefront-native-error-safety.mjs";
import "./verify-fulfillment-storefront-graphql-error-safety.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function repoPath(relativePath) {
  return path.join(repoRoot, relativePath);
}

function readRepo(relativePath) {
  return readFileSync(repoPath(relativePath), "utf8");
}

function fail(message) {
  failures.push(message);
}

function assertExists(relativePath, description) {
  if (!existsSync(repoPath(relativePath))) fail(description);
}

function assertContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (!found) fail(description);
}

function assertNotContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (found) fail(description);
}

const libPath = "crates/modules/rustok-fulfillment/storefront/src/lib.rs";
const modelPath = "crates/modules/rustok-fulfillment/storefront/src/model.rs";
const corePath = "crates/modules/rustok-fulfillment/storefront/src/core/mod.rs";
const uiPath = "crates/modules/rustok-fulfillment/storefront/src/ui/leptos.rs";
const i18nPath = "crates/modules/rustok-fulfillment/storefront/src/i18n.rs";
const manifestPath = "crates/modules/rustok-fulfillment/rustok-module.toml";
const transportPath = "crates/modules/rustok-fulfillment/storefront/src/transport.rs";
const graphqlPath = "crates/modules/rustok-fulfillment/storefront/src/transport/graphql_adapter.rs";
const nativeServerFunctionsPath = "crates/modules/rustok-fulfillment/storefront/src/transport/native_server_adapter/server_functions.rs";
const cargoPath = "crates/modules/rustok-fulfillment/storefront/Cargo.toml";
const commerceTransportPath = "crates/modules/rustok-commerce/storefront/src/transport/mod.rs";
const commerceUiPath = "crates/modules/rustok-commerce/storefront/src/ui/leptos/mod.rs";
const commerceCheckoutRuntimePath = "crates/modules/rustok-commerce/src/storefront_checkout_runtime.rs";
const commerceShippingPolicyPath = "crates/modules/rustok-commerce/src/storefront_shipping.rs";
const planPath = "crates/modules/rustok-fulfillment/docs/implementation-plan.md";
const registryPath = "docs/modules/registry.md";
const packagePath = "package.json";

for (const filePath of [libPath, modelPath, corePath, uiPath, i18nPath, manifestPath, transportPath, graphqlPath, nativeServerFunctionsPath, cargoPath, commerceTransportPath, commerceUiPath, planPath, registryPath, packagePath]) {
  assertExists(filePath, `${filePath}: expected fulfillment storefront FFA file`);
}

const lib = readRepo(libPath);
const model = readRepo(modelPath);
const core = readRepo(corePath);
const ui = readRepo(uiPath);
const i18n = readRepo(i18nPath);
const manifest = readRepo(manifestPath);
const transport = readRepo(transportPath);
const graphql = readRepo(graphqlPath);
const nativeServerFunctions = readRepo(nativeServerFunctionsPath);
const cargo = readRepo(cargoPath);
const commerceTransport = readRepo(commerceTransportPath);
const commerceUi = readRepo(commerceUiPath);
const commerceCheckoutRuntime = readRepo(commerceCheckoutRuntimePath);
const commerceShippingPolicy = readRepo(commerceShippingPolicyPath);
const nativeSelectionStart = commerceCheckoutRuntime.indexOf("pub async fn select_storefront_shipping_option(");
const nativeSelectionEnd = commerceCheckoutRuntime.indexOf("\n\nasync fn resolve_storefront_customer_id(", nativeSelectionStart);
if (nativeSelectionStart < 0 || nativeSelectionEnd < 0) {
  fail(commerceCheckoutRuntimePath + ": unable to isolate native shipping-selection runtime");
}
const nativeSelectionBody =
  nativeSelectionStart >= 0 && nativeSelectionEnd > nativeSelectionStart
    ? commerceCheckoutRuntime.slice(nativeSelectionStart, nativeSelectionEnd)
    : "";
const plan = readRepo(planPath);
const registry = readRepo(registryPath);
const packageJson = readRepo(packagePath);

for (const marker of [
  "mod model;",
  "pub mod core;",
  "FulfillmentShippingSelectionPanel",
  "StorefrontDeliveryGroup",
  "StorefrontShippingOption",
]) {
  assertContains(lib, marker, `${libPath}: expected storefront public surface marker ${marker}`);
}

for (const marker of ["StorefrontDeliveryGroup", "StorefrontShippingOption", "Serialize", "Deserialize"]) {
  assertContains(model, marker, `${modelPath}: expected module-owned DTO marker ${marker}`);
}
assertNotContains(model, "seller_scope", `${modelPath}: fulfillment storefront delivery-group model must not expose legacy seller_scope`);

for (const marker of [
  "SelectShippingOptionRequest",
  "ShippingSelectionLabels",
  "build_select_shipping_option_request",
  "format_shipping_option_price",
]) {
  assertContains(core, marker, `${corePath}: expected core-owned selection helper ${marker}`);
}
for (const marker of ["leptos::", "#[component]", "#[server", "GraphqlRequest", "web_sys::"]) {
  assertNotContains(core, marker, `${corePath}: core must stay UI/transport free (${marker})`);
}

for (const marker of [
  "FulfillmentView",
  "use_context::<UiRouteContext>()",
  "crate::i18n::t",
  "FulfillmentShippingSelectionPanel",
  "build_select_shipping_option_request",
  "on_select_shipping_option",
  "StorefrontDeliveryGroup",
  "StorefrontShippingOption",
]) {
  assertContains(ui, marker, `${uiPath}: expected fulfillment-owned selection UI marker ${marker}`);
}
if (!i18n.includes("declare_module_i18n!")) {
  for (const marker of ["UiMessages", "include_str!(\"../locales/en.ftl\")", "include_str!(\"../locales/ru.ftl\")", "t_for_locale"]) {
    assertContains(i18n, marker, `${i18nPath}: expected host-locale catalog marker ${marker}`);
  }
}
for (const marker of ["slot = \"checkout_shipping_handoff\"", "[provides.storefront_ui.i18n]", "leptos_locales_path = \"storefront/locales\""]) {
  assertContains(manifest, marker, `${manifestPath}: expected locale-aware storefront manifest marker ${marker}`);
}
for (const marker of ["crate::api", "rustok_commerce::", "GraphqlRequest", "#[server"]) {
  assertNotContains(ui, marker, `${uiPath}: UI adapter must not call commerce transport directly (${marker})`);
}

for (const marker of [
  "ShippingSelectionTransportError",
  "select_shipping_option",
  "execute_selected_transport",
  "selected_transport_path",
  "UiTransportError",
  "build_shipping_selection_updates",
  "impl ShippingSelectionError",
  "mod graphql_adapter;",
  "mod graphql_error_safety;",
  "mod native_server_adapter;",
]) {
  assertContains(transport, marker, `${transportPath}: expected owner transport facade marker ${marker}`);
}
for (const marker of [
  "pub seller_scope",
  "seller_scope: Option<String>",
  "normalize_optional(seller_scope)",
]) {
  assertNotContains(transport, marker, `${transportPath}: fulfillment selection transport seam must not expose legacy seller_scope (${marker})`);
}
for (const marker of ["crate::api", "rustok_commerce::", "GraphqlRequest", "#[server"]) {
  assertNotContains(transport, marker, `${transportPath}: owner transport facade must stay host-transport free (${marker})`);
}
for (const marker of ["SELECT_STOREFRONT_SHIPPING_OPTION_MUTATION", "GraphqlRequest::new", "build_shipping_selection_updates"]) {
  assertContains(graphql, marker, `${graphqlPath}: fulfillment must own GraphQL selection marker ${marker}`);
}
assertNotContains(graphql, "rustok_commerce::", `${graphqlPath}: fulfillment GraphQL adapter must not depend on commerce storefront internals`);
assertContains(nativeServerFunctions, "#[server", `${nativeServerFunctionsPath}: fulfillment native server-functions adapter must own a server-function endpoint shell`);
assertContains(nativeServerFunctions, "endpoint = \"fulfillment/select-shipping-option\"", `${nativeServerFunctionsPath}: fulfillment native server-functions adapter must expose the owner endpoint path`);
assertContains(nativeServerFunctions, "rustok_commerce::storefront_checkout_runtime", `${nativeServerFunctionsPath}: fulfillment native server-functions adapter must call the explicit commerce checkout runtime API`);
assertContains(nativeServerFunctions, "expect_context::<HostRuntimeContext>()", `${nativeServerFunctionsPath}: fulfillment native server-functions adapter must use the host runtime context`);
assertContains(nativeServerFunctions, "from_host_shipping_option_reader(", nativeServerFunctionsPath + ": native selection must consume the host-selected Cart shipping/Region/Tax runtime");
assertContains(nativeServerFunctions, "with_host_region_read_port(&runtime_ctx)", nativeServerFunctionsPath + ": native selection must retain the host-selected Region read port");
assertContains(commerceCheckoutRuntime, "shipping_option_read_port: Arc<dyn ShippingOptionReadPort>", commerceCheckoutRuntimePath + ": checkout runtime must retain the owner read port");
assertContains(commerceCheckoutRuntime, "pub fn with_shipping_option_read_port(", commerceCheckoutRuntimePath + ": checkout runtime must support host-selected shipping read ports");
if (
  nativeSelectionBody.indexOf("validate_storefront_shipping_option_selection(") < 0 ||
  nativeSelectionBody.indexOf("update_storefront_context(") < 0 ||
  nativeSelectionBody.indexOf("validate_storefront_shipping_option_selection(") >=
    nativeSelectionBody.indexOf("update_storefront_context(")
) {
  fail(
    commerceCheckoutRuntimePath +
      ": shipping-option validation must execute before update_storefront_context",
  );
}
assertContains(commerceCheckoutRuntime, "selected_shipping_option_id.is_none()", commerceCheckoutRuntimePath + ": native selection must preserve clearing selections without owner validation lookup");
assertContains(commerceCheckoutRuntime, "validate_storefront_shipping_option_selection(", commerceCheckoutRuntimePath + ": native selection must validate shipping options before cart mutation");
assertContains(commerceCheckoutRuntime, ".update_storefront_context(", commerceCheckoutRuntimePath + ": native selection must retain cart context mutation");
assertContains(commerceShippingPolicy, "pub(crate) async fn validate_storefront_shipping_option_selection(", commerceShippingPolicyPath + ": shared shipping-selection policy must exist");
assertContains(commerceShippingPolicy, "if !option.active", commerceShippingPolicyPath + ": shared shipping-selection policy must reject inactive options");
assertContains(commerceShippingPolicy, "is_metadata_visible_for_public_channel(", commerceShippingPolicyPath + ": shared shipping-selection policy must enforce channel visibility");
assertContains(commerceShippingPolicy, "is_shipping_option_compatible_with_profiles(", commerceShippingPolicyPath + ": shared shipping-selection policy must enforce shipping-profile compatibility");
assertContains(commerceShippingPolicy, "eq_ignore_ascii_case(currency_code)", commerceShippingPolicyPath + ": shared shipping-selection policy must enforce currency");
assertContains(nativeServerFunctions, "shared_get::<TransactionalEventBus>()", `${nativeServerFunctionsPath}: fulfillment native server-functions adapter must receive the event bus through the host runtime context`);
assertContains(commerceCheckoutRuntime, "host.db_clone()", `${commerceCheckoutRuntimePath}: selected checkout runtime receives DB from the host`);
assertContains(commerceCheckoutRuntime, "selected_shipping_option_read_from_host(host)", `${commerceCheckoutRuntimePath}: checkout selects the public Fulfillment reader independently of Cart`);
assertContains(commerceTransport, "select_shipping_option(", `${commerceTransportPath}: commerce SSR adapter must delegate shipping selection fallback policy to fulfillment owner facade`);
assertContains(commerceTransport, "rustok_fulfillment_storefront::transport::select_shipping_option", `${commerceTransportPath}: commerce compatibility adapter must delegate to owner transport facade`);

assertContains(commerceUi, "FulfillmentShippingSelectionPanel", `${commerceUiPath}: commerce host must render fulfillment-owned selection UI`);
assertContains(commerceUi, "transport::select_storefront_shipping_option", `${commerceUiPath}: commerce aggregate UI must call the fulfillment-owned shipping-selection facade`);
assertContains(plan, "verify-fulfillment-storefront-boundary.mjs", `${planPath}: local plan must mention storefront boundary guardrail`);
assertContains(registry, "verify-fulfillment-storefront-boundary.mjs", `${registryPath}: central registry must mention storefront boundary guardrail`);
assertContains(packageJson, "verify:fulfillment:storefront-boundary", `${packagePath}: expected fulfillment storefront boundary script`);
assertContains(packageJson, "npm run verify:fulfillment:storefront-boundary", `${packagePath}: aggregate FFA migration verification must include storefront fulfillment boundary`);

if (failures.length > 0) {
  console.error("fulfillment storefront boundary verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("fulfillment storefront boundary verification passed");
