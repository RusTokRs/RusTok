#!/usr/bin/env node

import { readFileSync } from "node:fs";
import { maskRustNonCode } from "./native-module-layout.mjs";

const root = new URL("../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, root), "utf8");
const failures = [];

const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};

const lib = read("crates/modules/rustok-commerce/src/lib.rs");
const mountedRuntime = read(
  "crates/modules/rustok-commerce/src/storefront_checkout_runtime_mounted.rs",
);
const legacyRuntime = read(
  "crates/modules/rustok-commerce/src/storefront_checkout_runtime.rs",
);
const stagedRuntime = read(
  "crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs",
);
const graphqlCheckout = read(
  "crates/modules/rustok-commerce/src/graphql/mutations/checkout.rs",
);
const restCheckout = read(
  "crates/modules/rustok-commerce/src/controllers/store/checkout.rs",
);
const nativeCheckout = read(
  "crates/modules/rustok-order/storefront/src/transport/native_server_adapter/server_functions.rs",
);
const journaledCheckout = read(
  "crates/modules/rustok-commerce/src/services/journaled_checkout.rs",
);
const orderPorts = read("crates/modules/rustok-order/src/ports.rs");

for (const [source, value, label] of [
  [
    lib,
    '#[path = "storefront_checkout_runtime_mounted.rs"]',
    "commerce root mounted storefront runtime",
  ],
  [
    mountedRuntime,
    '#[path = "storefront_checkout_runtime.rs"]',
    "private legacy compatibility module path",
  ],
  [
    mountedRuntime,
    'mod legacy;',
    "private legacy compatibility module declaration",
  ],
  [
    mountedRuntime,
    "pub async fn complete_storefront_checkout(",
    "mounted checkout completion facade",
  ],
  [
    mountedRuntime,
    "payment_provider_registry: rustok_payment::providers::PaymentProviderRegistry",
    "mounted provider registry input",
  ],
  [
    mountedRuntime,
    "idempotency_key: impl Into<String>",
    "mounted idempotency input",
  ],
  [
    mountedRuntime,
    "storefront_staged_checkout_runtime::complete_storefront_checkout(",
    "mounted staged delegation",
  ],
  [
    stagedRuntime,
    "pub async fn complete_storefront_checkout_input(",
    "resolver-scoped staged storefront entrypoint",
  ],
  [
    stagedRuntime,
    "pub async fn complete_storefront_checkout_input_with_product_runtime(",
    "composed staged storefront entrypoint",
  ],
  [
    stagedRuntime,
    "RecoveringStagedCheckoutService::new(staged, compensation)",
    "staged recovery composition",
  ],
  [
    stagedRuntime,
    "checkout_input.shipping_selections.clone()",
    "full shipping selection preservation",
  ],
  [
    stagedRuntime,
    "pub const fn public_code(&self)",
    "stable checkout public code contract",
  ],
  [
    stagedRuntime,
    "pub const fn public_message(&self)",
    "stable checkout public message contract",
  ],
  [
    stagedRuntime,
    "pub const fn retryable(&self)",
    "stable checkout retryability contract",
  ],
  [
    stagedRuntime,
    "StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable",
    "temporary dependency failure classification",
  ],
  [stagedRuntime, "map_owner_port_error(", "owner port failure classification"],
  [
    stagedRuntime,
    "const STOREFRONT_STAGED_CHECKOUT_OWNER: &str =",
    "staged checkout owner constant",
  ],
  [
    stagedRuntime,
    '"rustok_commerce.recovering_staged_checkout";',
    "staged checkout owner value",
  ],
  [
    stagedRuntime,
    "const STOREFRONT_STAGED_CHECKOUT_BOUNDARY: &str =",
    "staged checkout boundary constant",
  ],
  [
    stagedRuntime,
    '"commerce_storefront_staged_checkout_runtime";',
    "staged checkout boundary value",
  ],
  [stagedRuntime, "fn map_checkout_error(", "typed staged checkout mapper"],
  [
    stagedRuntime,
    ".map_err(|error| map_checkout_error(&cart_port_context, cart_id, actor_id, error))",
    "context-aware staged checkout callsite",
  ],
  [
    stagedRuntime,
    "crate::RecoveringStagedCheckoutError::StagedAndCompensation {",
    "staged and compensation branch",
  ],
  [
    stagedRuntime,
    "compensation: crate::CheckoutCompensationError::ManualReconciliation(_)",
    "manual reconciliation branch",
  ],
  [
    stagedRuntime,
    "crate::RecoveringStagedCheckoutError::StagedAndJournal { .. }",
    "staged and journal branch",
  ],
  [
    stagedRuntime,
    "crate::RecoveringStagedCheckoutError::Journal(_)",
    "journal branch",
  ],
  [
    stagedRuntime,
    "crate::RecoveringStagedCheckoutError::Staged(_)",
    "staged failure branch",
  ],
  [
    stagedRuntime,
    "StorefrontStagedCheckoutRuntimeError::ReconciliationRequired",
    "reconciliation outcome",
  ],
  [
    stagedRuntime,
    "StorefrontStagedCheckoutRuntimeError::CompensationPending",
    "compensation pending outcome",
  ],
  [
    stagedRuntime,
    "StorefrontStagedCheckoutRuntimeError::CheckoutFailed",
    "checkout failed outcome",
  ],
  [stagedRuntime, "error = ?error", "typed recovery error log"],
  [
    stagedRuntime,
    "owner = STOREFRONT_STAGED_CHECKOUT_OWNER",
    "staged checkout owner log",
  ],
  [
    stagedRuntime,
    "correlation_id = %context.correlation_id",
    "correlation log",
  ],
  [stagedRuntime, "tenant_id = %context.tenant_id", "tenant log"],
  [stagedRuntime, "channel = ?context.channel", "channel log"],
  [stagedRuntime, "actor_id = %actor_id", "actor log"],
  [stagedRuntime, "cart_id = %cart_id", "cart log"],
  [
    stagedRuntime,
    'operation = "complete_storefront_checkout"',
    "operation log",
  ],
  [stagedRuntime, "error_kind,", "error-kind log"],
  [stagedRuntime, "public_code = public.public_code()", "public code log"],
  [stagedRuntime, "retryable = public.retryable()", "retryability log"],
  [
    stagedRuntime,
    "boundary = STOREFRONT_STAGED_CHECKOUT_BOUNDARY",
    "runtime boundary log",
  ],
  [
    graphqlCheckout,
    "complete_storefront_checkout_input(",
    "GraphQL resolver-scoped checkout entrypoint",
  ],
  [
    graphqlCheckout,
    "payment_provider_registry_from_context(ctx)",
    "GraphQL host provider registry",
  ],
  [
    graphqlCheckout,
    "storefront_checkout_graphql_error",
    "GraphQL stable checkout mapper",
  ],
  [
    graphqlCheckout,
    "PaymentCollectionCreateOrReuseRequest",
    "GraphQL payment collection owner request",
  ],
  [
    graphqlCheckout,
    ".collection_create_or_reuse_port()",
    "GraphQL payment collection owner port",
  ],
  [
    graphqlCheckout,
    ".create_or_reuse_collection(",
    "GraphQL payment collection owner operation",
  ],
  [
    graphqlCheckout,
    "payment_collection_owner_graphql_error(",
    "GraphQL stable payment collection mapper",
  ],
  [
    graphqlCheckout,
    'extensions.set("code", code)',
    "GraphQL public error code extension",
  ],
  [
    graphqlCheckout,
    'extensions.set("retryable", retryable)',
    "GraphQL public retryability extension",
  ],
  [
    graphqlCheckout,
    'extensions.set("reconciliation_required", reconciliation_required)',
    "GraphQL payment reconciliation extension",
  ],
  [
    restCheckout,
    "complete_storefront_checkout_input_with_product_runtime(",
    "REST composed checkout entrypoint",
  ],
  [
    restCheckout,
    "runtime.product_catalog_read_runtime()",
    "REST full selected Product runtime",
  ],
  [
    restCheckout,
    "runtime.payment_provider_registry()",
    "REST host provider registry",
  ],
  [
    restCheckout,
    "let idempotency_key = required_idempotency_key(&headers)?;",
    "REST explicit idempotency identity",
  ],
  [
    restCheckout,
    "payment_collection_http_error(",
    "REST stable payment collection mapper",
  ],
  [
    nativeCheckout,
    "services::storefront_staged_checkout_runtime",
    "native staged runtime import",
  ],
  [
    nativeCheckout,
    "complete_storefront_checkout_with_product_runtime(",
    "native composed checkout entrypoint",
  ],
  [
    nativeCheckout,
    "product_catalog_read_runtime",
    "native full selected Product runtime",
  ],
  [
    nativeCheckout,
    "payment_provider_registry",
    "native host provider registry",
  ],
  [
    nativeCheckout,
    "native_checkout_runtime_error",
    "native stable checkout mapper",
  ],
  [nativeCheckout, "error.public_code()", "native stable checkout code"],
  [nativeCheckout, "error.public_message()", "native stable checkout message"],
  [
    orderPorts,
    "match order.status_kind()",
    "typed checkout order lifecycle recovery",
  ],
  [
    orderPorts,
    "OrderStatusKind::Unknown",
    "unknown checkout order lifecycle fail-close",
  ],
]) {
  requireText(source, value, label);
}

const between = (source, start, end, label) => {
  const startIndex = source.indexOf(start);
  const endIndex = source.indexOf(end, startIndex + start.length);
  if (startIndex < 0 || endIndex < 0) {
    failures.push(label + ": unable to isolate source block");
    return "";
  }
  return source.slice(startIndex, endIndex);
};

const stagedCompletion = between(
  stagedRuntime,
  "pub async fn complete_storefront_checkout_input_with_product_runtime(",
  "async fn resolve_customer_id(",
  "staged storefront checkout completion",
);
const stagedCompletionCode = maskRustNonCode(stagedCompletion);
const providerBinding = stagedCompletionCode.indexOf(
  "let pipeline = pipeline.with_payment_provider_registry(payment_provider_registry);",
);
const stagedConstruction = stagedCompletionCode.search(
  /let staged = crate::StagedCheckoutService::new\(\s*plan_builder,\s*pipeline,\s*cart_binding\.atomic\.handle,/,
);
if (providerBinding < 0 || stagedConstruction <= providerBinding) {
  failures.push("staged provider registry composition: pass the selected registry into the pipeline before staging");
}

const journaledCompletion = maskRustNonCode(journaledCheckout)
  .split("pub async fn complete_checkout(")[1] ?? "";
const journaledDelegation = [
  String.raw`RecoveringStagedCheckoutService::new\(staged, compensation\)\s*`,
  String.raw`\.complete_checkout\(tenant_id, actor_id, idempotency_key, input\)\s*`,
  String.raw`\.await\s*\.map_err\(Into::into\)\s*\}`,
].join("");
if (!new RegExp(journaledDelegation).test(journaledCompletion)) {
  failures.push("journaled staged delegation: completion must return the recovering service result");
}

const graphqlCompletion = between(
  graphqlCheckout,
  "    async fn complete_storefront_checkout(",
  "    async fn create_shipping_option(",
  "GraphQL storefront checkout completion",
);

const forbiddenCheckoutSources = [
  [mountedRuntime, "mounted storefront facade"],
  [graphqlCompletion, "GraphQL storefront checkout completion"],
  [restCheckout, "REST storefront checkout"],
  [nativeCheckout, "native storefront checkout"],
];
forbidText(
  legacyRuntime,
  "pub async fn complete_storefront_checkout(",
  "legacy checkout completion must stay removed",
);

for (const operation of [
  ".admit_storefront_checkout_cart(",
  ".with_shipping_option_read_port(runtime.cart_shipping_runtime().reader())",
  "admitted.bind_atomic_checkout(",
  "cart_binding.identity_read_port",
  "let compensation = crate::CheckoutCompensationService::new(",
]) {
  requireText(stagedRuntime, operation, "single Cart owner for storefront checkout");
}
forbidText(stagedRuntime, "cart_binding.recovery_port", "no buyer Cart port in compensation");
for (const constructor of [
  "in_process_cart_storefront_port(",
  "bind_in_process_atomic_cart_checkout_with_pricing(",
  "in_process_cart_checkout_identity_read_port(",
  "in_process_cart_checkout_port(",
]) {
  forbidText(stagedRuntime, constructor, "split Cart owner in storefront checkout");
}

for (const [source, label] of forbiddenCheckoutSources) {
  for (const value of [
    "CheckoutService::new",
    "JournaledCheckoutService::new",
    "CheckoutPlanBuilder::new",
    "CheckoutStagePipeline::new",
    "RecoveringStagedCheckoutService::new",
    "admit_in_process_storefront_checkout_cart",
    "bind_in_process_atomic_cart_checkout_with_pricing",
    "PrepareCartCheckoutSnapshotRequest",
    "rustok_marketplace_allocation::MarketplaceAllocationService::new(",
    "rustok_marketplace_commission::MarketplaceCommissionService::new(",
    "rustok_marketplace_ledger::MarketplaceLedgerService::new(",
    "rustok_marketplace_balance::MarketplaceBalanceService::new(",
    "rustok_marketplace_balance::MarketplaceLedgerService::new(",
  ]) {
    forbidText(
      source,
      value,
      "duplicate, foreign-service, or legacy checkout construction in " + label,
    );
  }
}
forbidText(
  graphqlCompletion,
  "rustok_region::RegionService::new(",
  "GraphQL storefront checkout completion direct RegionService construction",
);

for (const [source, value, label] of [
  [mountedRuntime, "pub use legacy::*;", "mounted wildcard legacy export"],
  [
    mountedRuntime,
    "legacy::complete_storefront_checkout",
    "mounted legacy completion export",
  ],
  [
    restCheckout,
    "recovering_checkout_http_error",
    "REST private staged error mapper drift",
  ],
  [
    restCheckout,
    "staged_checkout_http_error",
    "REST private checkout error mapper drift",
  ],
  [restCheckout, "err.to_string()", "REST raw payment error display"],
  [
    graphqlCheckout,
    "PaymentService::new(",
    "GraphQL concrete Payment service construction",
  ],
  [
    graphqlCheckout,
    "Error::new(error.to_string())",
    "GraphQL raw checkout error display",
  ],
  [
    graphqlCheckout,
    ".find_reusable_collection_by_cart(tenant_id, cart.id)\n            .await?",
    "GraphQL raw reusable payment error propagation",
  ],
  [
    nativeCheckout,
    "ServerFnError::new(error.to_string())",
    "native raw checkout error display",
  ],
  [
    nativeCheckout,
    "ServerFn(error.to_string())",
    "native transport raw server error display",
  ],
  [
    stagedRuntime,
    '#[error("checkout request is invalid: {0}")]',
    "runtime validation detail display",
  ],
  [stagedRuntime, "eprintln!(", "staged checkout raw stderr output"],
  [stagedRuntime, "println!(", "staged checkout stdout output"],
  [stagedRuntime, "dbg!(", "staged checkout debug macro"],
  [
    stagedRuntime,
    "DEBUG STAGED CHECKOUT ERROR",
    "staged checkout debug marker",
  ],
  [
    orderPorts,
    "match order.status.as_str()",
    "raw checkout order lifecycle matching",
  ],
  [
    orderPorts,
    '"confirmed" | "paid" | "shipped" | "delivered"',
    "raw checkout order lifecycle alternatives",
  ],
]) {
  forbidText(source, value, label);
}

const stagedMapperUses =
  stagedRuntime.match(
    /map_checkout_error\(&cart_port_context, cart_id, actor_id, error\)/g,
  ) ?? [];
if (stagedMapperUses.length !== 1) {
  failures.push(
    `expected one context-aware staged checkout mapper callsite, found ${stagedMapperUses.length}`,
  );
}

if (failures.length > 0) {
  console.error(
    "Commerce storefront staged checkout cutover verification failed:",
  );
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "✔ REST, GraphQL, native, and mounted storefront checkout delegate to typed owner boundaries with host-selected Product/Payment capabilities; recovery failures retain typed correlation context without raw stderr output",
);
