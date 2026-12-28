#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? path.resolve(configuredRoot)
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (relativePath) => readFileSync(path.join(root, relativePath), "utf8");
const failures = [];

const paths = {
  source: "crates/modules/rustok-commerce/src/services/checkout_compensation_owner_ports.rs",
  facade: "crates/modules/rustok-commerce/src/services/checkout_compensation_error_safe.rs",
  retired: "crates/modules/rustok-commerce/src/services/checkout_compensation.rs",
  evidence:
    "crates/modules/rustok-commerce/contracts/evidence/checkout-compensation-public-envelope-safety-source-review.json",
  doc: "crates/modules/rustok-commerce/docs/checkout-compensation-public-envelope-safety.md",
  plan: "crates/modules/rustok-commerce/docs/implementation-plan.md",
};

const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const requireCount = (source, value, expected, label) => {
  const count = source.split(value).length - 1;
  if (count !== expected) failures.push(`${label}: expected ${expected}, found ${count}`);
};

function functionBody(source, functionName) {
  const signature = new RegExp(
    `(?:pub(?:\\([^)]*\\))?\\s+)?(?:async\\s+)?fn\\s+${functionName}(?:<[^>]*>)?\\s*\\(`,
  );
  const match = signature.exec(source);
  if (!match) {
    failures.push(`missing function ${functionName}`);
    return "";
  }
  const openBrace = source.indexOf("{", match.index);
  let depth = 0;
  for (let index = openBrace; index >= 0 && index < source.length; index += 1) {
    if (source[index] === "{") depth += 1;
    if (source[index] === "}") {
      depth -= 1;
      if (depth === 0) return source.slice(openBrace, index + 1);
    }
  }
  failures.push(`unterminated function ${functionName}`);
  return "";
}

function requireOrder(source, markers, label) {
  let previous = -1;
  for (const marker of markers) {
    const index = source.indexOf(marker);
    if (index < 0) {
      failures.push(`${label}: missing ${marker}`);
      return;
    }
    if (index <= previous) {
      failures.push(`${label}: ${marker} is out of order`);
      return;
    }
    previous = index;
  }
}

const source = read(paths.source);
const evidence = JSON.parse(read(paths.evidence));
const doc = read(paths.doc);
const plan = read(paths.plan);

if (existsSync(path.join(root, paths.retired))) failures.push("unmounted compensation executor must not return");
const facade = read(paths.facade);
for (const marker of [
  'ManualReconciliation(String)', 'Conflict(String)', 'Boundary {', 'CompensationAndJournal {',
]) requireText(source, marker, 'active compensation error shape');
for (const forbidden of [
  'Payment(#[from] PaymentError)', 'Order(#[from] OrderError)',
  'CheckoutCompensationError::ManualReconciliation(format!',
  'CheckoutCompensationError::Conflict(format!',
  'status={}, lease_owner={}', 'unsupported checkout stage `{other}`',
]) forbidText(source, forbidden, 'active compensation envelope');
for (const message of [
  "checkout operation cannot be claimed for compensation",
  "captured checkout state requires refund reconciliation",
  "payment compensation result does not match checkout operation",
  "payment collection is not cancelled after checkout compensation",
  "checkout records a payment collection but payment owner returned no compensation result",
  "order compensation result does not match checkout operation",
  "order is not cancelled after checkout compensation",
  "checkout records an order but order owner returned no compensation result",
  "consumed inventory reservation requires reconciliation",
  "inventory reservation state does not allow compensation",
  "checkout stage does not allow compensation",
]) requireText(source, `"${message}"`, 'stable active branch reason');
requireText(facade, 'wrap_checkout_order_compensation_port', 'selected and sanitized Order owner');
requireText(facade, 'wrap_checkout_payment_compensation_port', 'selected and sanitized Payment owner');
requireText(facade, 'wrap_inventory_reservation_identity_port', 'selected and sanitized Inventory owner');
requireText(facade, 'kind: error.kind', 'retain owner kind');
requireText(facade, 'code: error.code', 'retain owner code');
requireText(facade, 'retryable: error.retryable', 'retain owner retryability');

const compensate = functionBody(source, "compensate");
for (const marker of [
  ".claim_compensation(",
  "if current.status == CheckoutOperationStatus::Compensated.as_str()",
  "return Ok(current);",
  "compensation_error_code(&compensation)",
  "let message = compensation.to_string();",
  ".mark_compensation_retryable(",
  "Ok(_) => Err(compensation)",
  "CheckoutCompensationError::CompensationAndJournal",
]) requireText(compensate, marker, `${paths.source}: preserved compensation journal flow`);
requireOrder(
  compensate,
  [
    "compensation_error_code(&compensation)",
    "let message = compensation.to_string();",
    ".mark_compensation_retryable(",
  ],
  `${paths.source}: journal code-message-mutation order`,
);

const payment = functionBody(source, "compensate_payment");
for (const marker of [
  ".compensate_checkout_payment(", "snapshot.collection_id.is_nil()", "snapshot.captured_amount.is_zero()",
  "PaymentCollectionStatusKind::Cancelled",
]) requireText(payment, marker, "active Payment settlement proof");
const order = functionBody(source, "compensate_order");
for (const marker of [
  ".compensate_checkout_order(", "snapshot.order_id.is_nil()", "OrderStatusKind::Cancelled",
]) requireText(order, marker, "active Order settlement proof");
const inventory = functionBody(source, "release_remaining_reservations");
for (const marker of [
  ".list_by_operation(tenant_id, operation.id)", "CheckoutInventoryReservationStatus::Reserved.as_str()",
  ".release_inventory_by_identity(", "released.reservation_id != reservation.reservation_id",
  "released.external_id != reservation.external_id", "released.variant_id != reservation.variant_id",
  ".mark_released(tenant_id, reservation.reservation_id)", "CheckoutInventoryReservationStatus::Consumed.as_str()",
]) requireText(inventory, marker, "active Inventory settlement proof");
const cart = functionBody(source, "finish_compensation");
for (const marker of [
  "CartService::settle_failed_checkout_in_tx(", "CartStatus::CheckingOut | CartStatus::Active",
  "CartStatus::Completed", "txn.rollback()", "txn.commit()",
]) requireText(cart, marker, "active Cart transaction");

const boundary = functionBody(source, "boundary_error");
for (const marker of [
  "CheckoutCompensationError::Boundary {",
  "stage,",
  "code: error.code",
  "message: error.message",
  "retryable: error.retryable",
]) requireText(boundary, marker, `${paths.source}: unchanged boundary envelope`);

const codes = functionBody(source, "compensation_error_code");
for (const marker of [
  '"checkout.compensation_manual_reconciliation"',
  '"checkout.compensation_boundary_failed"',
  '"checkout.compensation_inventory_failed"',
  '"checkout.compensation_failed"',
]) requireText(codes, marker, `${paths.source}: preserved compensation code`);

if (
  evidence.status !==
  "commerce_checkout_compensation_public_envelope_safety_source_reviewed_unvalidated"
) failures.push(`${paths.evidence}: unexpected status ${evidence.status}`);
for (const [key, expected] of Object.entries({
  manual_reconciliation_state_site_count: 7,
  conflict_state_site_count: 10,
  total_state_envelope_site_count: 17,
  dynamic_uuid_in_state_envelopes: false,
  dynamic_status_in_state_envelopes: false,
  dynamic_lease_owner_in_state_envelopes: false,
  stable_branch_specific_messages: true,
  compensation_error_codes_preserved: true,
  journal_message_persistence_preserved: true,
  transparent_owner_error_envelopes_closed: false,
  boundary_error_envelope_closed: false,
  compensation_and_journal_envelope_closed: false,
  broad_ecommerce_cleanup_closed: false,
})) {
  if (evidence.source_contract?.[key] !== expected) {
    failures.push(`${paths.evidence}: source_contract.${key} must be ${expected}`);
  }
}
for (const key of [
  "tests_run",
  "cargo_run",
  "format_run",
  "verifiers_run",
  "workflow_checks_run",
  "ci_run",
  "compile_proven",
  "runtime_proven",
]) {
  if (evidence.validation?.[key] !== false) {
    failures.push(`${paths.evidence}: validation.${key} must remain false`);
  }
}

requireText(doc, "Status: **source-ready / unvalidated**", `${paths.doc}: status`);
requireText(doc, "seven manual-reconciliation branches and ten conflict branches", `${paths.doc}: site count`);
requireText(doc, "They also no longer include runtime status or lease-owner values.", `${paths.doc}: payload policy`);
requireText(doc, "leaves `CheckoutCompensationError::Boundary`", `${paths.doc}: remaining boundary`);
requireText(
  plan,
  "Finish correlation-safe mapper cleanup",
  `${paths.plan}: broad ecommerce cleanup remains open`,
);

if (failures.length > 0) {
  console.error("Commerce checkout compensation public-envelope verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "Active checkout compensation state envelopes are static and its selected owner and transaction boundaries are preserved; historical evidence remains historical",
);
