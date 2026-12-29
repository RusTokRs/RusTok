#!/usr/bin/env node
/**
 * Commerce checkout owner-stage boundary.
 *
 * Every checkout stage reaches its owner through a port, and every port
 * rejection is projected onto a sanitized stage boundary before the stage mapper
 * sees it:
 *
 * - order: selected `CheckoutOrderProjectionReadPort` (owner policy + bounded `PortError`),
 *   projected by `CheckoutOrderStageError::owner_read_failure`;
 * - payment and fulfillment: sanitizing owner adapters mounted by the stage
 *   facades;
 * - order settlement: the sanitizing settlement port owned by Commerce.
 *
 * A stage that owns an owner service directly bypasses the policy and the
 * sanitizer, so `OrderService`, `PaymentService`, `FulfillmentService`, and the
 * provider journal are forbidden in every stage and in the mounted pipeline.
 */
import { readFileSync, existsSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL("../../", import.meta.url);
const read = (file) => readFileSync(new URL(file, root), "utf8");
const failures = [];
const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const requireRetired = (file) => {
  if (existsSync(new URL(file, root))) {
    failures.push(`${file}: retired source must not return`);
  }
};

const services = read("crates/modules/rustok-commerce/src/services/mod.rs");
const orderStageFacade = read(
  "crates/modules/rustok-commerce/src/services/checkout_order_stages.rs",
);
const paymentStageFacade = read(
  "crates/modules/rustok-commerce/src/services/checkout_payment_stages.rs",
);
const fulfillmentStageFacade = read(
  "crates/modules/rustok-commerce/src/services/checkout_fulfillment_stages.rs",
);
const pipeline = read(
  "crates/modules/rustok-commerce/src/services/checkout_stage_pipeline_owner_ports.rs",
);
const orderContract = read("crates/modules/rustok-order/ports/src/checkout.rs");
const orderCompletionOwner = read("crates/modules/rustok-order/src/ports.rs");
const orderRecoveryOwner = read("crates/modules/rustok-order/src/checkout_order_recovery.rs");
const paymentOwner = read("crates/modules/rustok-payment/ports/src/checkout_execution.rs");
const paymentPolicy = read(
  "crates/modules/rustok-payment/src/checkout_execution/validation_errors.rs",
);
const fulfillmentOwner = read("crates/modules/rustok-fulfillment/ports/src/checkout_execution.rs");
const fulfillmentNative = read("crates/modules/rustok-fulfillment/src/checkout_execution.rs");
const storefrontCheckout = read("crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs");
const hostComposition = read("apps/server/src/services/commerce_provider_runtime.rs");
const orderSettlementOwner = read(
  "crates/modules/rustok-order/src/checkout_payment_settlement.rs",
);

requireRetired(
  "crates/modules/rustok-commerce/src/services/checkout_order_stages_legacy.rs",
);
requireRetired(
  "crates/modules/rustok-commerce/src/services/checkout_stage_pipeline.rs",
);

requireText(
  services,
  '#[path = "checkout_stage_pipeline_owner_ports.rs"]',
  "commerce services mount",
);

for (const [source, label, required] of [
  [
    orderStageFacade,
    "order stage",
    [
      "order_projection: Arc<dyn CheckoutOrderProjectionReadPort>",
      "read_checkout_order(",
      "ReadCheckoutOrderProjectionRequest {",
      "fn owner_read_failure(",
      "CheckoutOrderBoundaryFailure::from_port_error(error)",
    ],
  ],
  [
    paymentStageFacade,
    "payment stage",
    [
      "CheckoutPaymentExecutionPort",
      "prepare_checkout_collection(",
      "authorize_checkout_collection(",
      "capture_checkout_collection(",
      "read_checkout_collection(",
    ],
  ],
  [
    fulfillmentStageFacade,
    "fulfillment stage",
    [
      "CheckoutFulfillmentExecutionPort",
      "CheckoutOrderPaymentSettlementPort",
      "ensure_checkout_fulfillments(",
      "read_checkout_fulfillments(",
      "settle_checkout_payment(",
    ],
  ],
  [
    pipeline,
    "mounted pipeline",
    [
      "self.order_stage\n            .load_payment_ready_state",
      "self.payment_stage\n            .load_payment_captured_state",
      "self.fulfillment_stage\n            .load_fulfillment_created_state",
    ],
  ],
]) {
  for (const value of required) requireText(source, value, label);
}

for (const [value, label] of [
  [".with_causation_id(operation_id.to_string())", "order-stage read causation"],
  [".with_deadline(Duration::from_secs(CHECKOUT_ORDER_READ_DEADLINE_SECONDS))", "order-stage read deadline"],
]) {
  requireText(orderStageFacade, value, label);
}

for (const [value, label] of [
  ["payment_execution_boundary::sanitize_owner_error", "selected owner error mapping"],
  ["payment_port: Arc<dyn CheckoutPaymentExecutionPort>", "selected Payment port"],
]) {
  requireText(paymentStageFacade, value, label);
}

for (const [value, label] of [
  ["mod fulfillment_execution_port", "fulfillment-stage owner port module"],
  ["struct SanitizingCheckoutFulfillmentExecutionPort", "fulfillment-stage owner adapter"],
  ["struct SanitizingCheckoutOrderPaymentSettlementPort", "order-settlement owner adapter"],
]) {
  requireText(fulfillmentStageFacade, value, label);
}

for (const [source, label] of [
  [orderStageFacade, "order stage"],
  [paymentStageFacade, "payment stage"],
  [fulfillmentStageFacade, "fulfillment stage"],
  [pipeline, "mounted pipeline"],
]) {
  for (const value of [
    "PaymentService",
    "FulfillmentService",
    "PaymentProviderOperationJournal",
    "PaymentOrchestrationService",
    "FROM fulfillments",
    "SELECT id FROM fulfillments",
  ]) {
    forbidText(source, value, label);
  }
  // OrderServiceRuntime is an admitted runtime carrier, not the concrete service.
  if (/\bOrderService\b/.test(source)) failures.push(`${label}: forbidden OrderService`);
}

for (const [source, label, port, operation] of [
  [
    orderContract,
    "order completion owner",
    "CheckoutCompletionPort",
    "complete_checkout(",
  ],
  [
    paymentOwner,
    "payment owner",
    "CheckoutPaymentExecutionPort",
    "prepare_checkout_collection(",
  ],
  [
    fulfillmentOwner,
    "fulfillment owner",
    "CheckoutFulfillmentExecutionPort",
    "ensure_checkout_fulfillments(",
  ],
  [
    orderContract,
    "order settlement owner",
    "CheckoutOrderPaymentSettlementPort",
    "settle_checkout_payment(",
  ],
]) {
  requireText(source, `trait ${port}`, label);
  requireText(source, operation, label);
}

requireText(orderCompletionOwner, "pub use rustok_order_ports::{", "single defining Order completion identity");
forbidText(orderCompletionOwner, "pub trait CheckoutCompletionPort", "single defining Order completion identity");
requireText(orderSettlementOwner, "pub use rustok_order_ports::{", "single defining Order settlement identity");
forbidText(orderSettlementOwner, "pub trait CheckoutOrderPaymentSettlementPort", "single defining Order settlement identity");
requireText(orderSettlementOwner, "mark_paid(", "native Order payment settlement");
requireText(fulfillmentStageFacade, "rustok_order_ports::CheckoutOrderPaymentSettlementPort", "Commerce consumes portable settlement contract");
for (const source of [fulfillmentStageFacade, pipeline]) {
  forbidText(source, "rustok_order::in_process_checkout_order_payment_settlement_port", "Commerce must not construct a local settlement writer");
  forbidText(source, "rustok_order::InProcessCheckoutOrderPaymentSettlementPort", "Commerce must not construct a local settlement writer");
}
requireText(fulfillmentStageFacade, "rustok_order_ports::validate_checkout_payment_settlement_response", "selected settlement response correlation");
requireText(fulfillmentStageFacade, "self.require_order_payment_port()?;", "settlement withdrawal refuses before fulfillment effects");
requireText(storefrontCheckout, "runtime.selected_checkout_order_settlement()", "fresh checkout requires selected settlement");
requireText(storefrontCheckout, "read_completed_checkout(", "completed receipt can be read with a withheld writer");
requireText(hostComposition, "host.shared_get::<Option<Settlement>>()", "authoritative optional host settlement selection");
requireText(hostComposition, "binding.checkout_payment_settlement()", "public registration selects settlement");
requireText(hostComposition, "rustok_order::InProcessCheckoutOrderPaymentSettlementPort::new_with_runtime(", "native settlement factory belongs to host");
requireText(storefrontCheckout, "runtime.selected_checkout_order_lifecycle()", "fresh checkout requires selected lifecycle and identity bundle");
requireText(hostComposition, "host.shared_get::<Option<OrderLifecycle>>()", "authoritative optional lifecycle selection");
requireText(hostComposition, "binding.checkout_order_lifecycle()", "public registration selects lifecycle");
requireText(hostComposition, "rustok_order::in_process_checkout_order_lifecycle_binding(", "native lifecycle factory only at host");
forbidText(pipeline, "with_order_native_runtime(", "staged pipeline cannot reconstruct native Order writers");
requireText(fulfillmentNative, "pub use rustok_fulfillment_ports::{", "single defining Fulfillment port identity");
forbidText(fulfillmentNative, "pub trait CheckoutFulfillmentExecutionPort", "single defining Fulfillment port identity");
forbidText(fulfillmentStageFacade, "rustok_fulfillment::in_process_checkout_fulfillment_execution_port", "consumer may not manufacture execution authority");
requireText(fulfillmentStageFacade, "rustok_fulfillment_ports::validate_checkout_fulfillment_response", "selected response validation");
requireText(storefrontCheckout, "selected_fulfillment_execution_port()", "fresh and recovered checkout use selected execution authority");
requireText(hostComposition, "host.shared_get::<Option<Execution>>()", "authoritative optional host execution selection");
if (!/in_process_checkout_fulfillment_execution_port\(\s*host\.db_clone\(\),?\s*\)/.test(hostComposition)) failures.push("native execution composition stays in host: missing selected host factory");

requireText(
  paymentPolicy,
  ".require_policy(PortCallPolicy::read())",
  "payment owner read policy",
);
requireText(
  paymentPolicy,
  ".require_policy(PortCallPolicy::write())",
  "payment owner write policy",
);
requireText(
  fulfillmentNative,
  "require_policy(PortCallPolicy::",
  "fulfillment owner policy",
);
requireText(
  orderSettlementOwner,
  "require_policy(PortCallPolicy::",
  "order settlement owner policy",
);

for (const [value, label] of [
  ["pub struct InProcessCheckoutOrderProjectionReadPort", "order projection reader"],
  ["read_checkout_order(", "order recovery read operation"],
  ["context.require_policy(PortCallPolicy::read())?;", "order recovery read policy"],
]) requireText(orderRecoveryOwner, value, label);
forbidText(orderRecoveryOwner, "recover_existing_checkout(", "obsolete recovery writer");
forbidText(orderRecoveryOwner, ".confirm_order(", "projection may not confirm Order");
forbidText(orderStageFacade, "CheckoutOrderRecoveryAdapter", "consumer must not construct reader");
requireText(orderStageFacade, "validate_checkout_order_projection_response", "selected projection proof");
requireText(storefrontCheckout, "selected_checkout_order_projection()", "checkout projection authority required");
requireText(hostComposition, "host.shared_get::<Option<Projection>>()", "authoritative optional projection selection");
requireText(hostComposition, "binding.checkout_order_projection()", "public registry projection selection");


if (failures.length > 0) {
  console.error("Checkout owner-stage boundary verification failed:");
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "✔ Checkout order, payment, fulfillment, order settlement, and pipeline recovery use sanitized owner boundaries",
);
