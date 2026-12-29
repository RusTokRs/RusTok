#!/usr/bin/env node

import { readFileSync } from 'node:fs';

const root = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const failures = [];
const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};

const services = read('crates/modules/rustok-commerce/src/services/mod.rs');
const facade = read('crates/modules/rustok-commerce/src/services/checkout_compensation_error_safe.rs');
const retained = read('crates/modules/rustok-commerce/src/services/checkout_compensation_owner_ports.rs');
const mounted = `${facade}\n${retained}`;
const order = read('crates/modules/rustok-order/ports/src/checkout.rs');
const orderNative = read('crates/modules/rustok-order/src/checkout_compensation.rs');
const payment = read('crates/modules/rustok-payment/ports/src/checkout_compensation.rs');
const paymentNative = read('crates/modules/rustok-payment/src/checkout_compensation.rs');
requireText(paymentNative, 'impl CheckoutPaymentCompensationPort for InProcessCheckoutPaymentCompensationPort', 'native selected Payment implementation');
const inventory = read('crates/modules/rustok-inventory/ports/src/lib.rs');

requireText(
  services,
  '#[path = "checkout_compensation_error_safe.rs"]\nmod checkout_compensation;',
  'commerce services mount',
);
forbidText(
  services.replace(
    '#[path = "checkout_compensation_error_safe.rs"]\nmod checkout_compensation;',
    '',
  ),
  'mod checkout_compensation;',
  'duplicate commerce compensation mount',
);

for (const marker of [
  'include!("checkout_compensation_owner_ports.rs");',
  'mod payment_compensation_boundary {',
  'use super::rustok_order_shim as rustok_order;',
  'use super::rustok_inventory_shim as rustok_inventory;',
  'wrap_checkout_payment_compensation_port(',
  'wrap_checkout_order_compensation_port(',
  'wrap_inventory_reservation_identity_port(',
]) requireText(facade, marker, 'mounted combined compensation facade');

for (const value of [
  'CheckoutOrderCompensationPort',
  'CheckoutPaymentCompensationPort',
  'InventoryReservationIdentityPort',
  'compensate_checkout_order(',
  'compensate_checkout_payment(',
  'release_inventory_by_identity(',
  'with_causation_id(',
  'with_idempotency_key(',
  'with_deadline(',
]) requireText(mounted, value, 'mounted commerce compensation');

for (const value of [
  'OrderService',
  'PaymentService',
  'PaymentProviderOperationJournal',
  'PaymentOrchestrationService',
  'InventoryService',
  'CartService',
  'CancelPaymentInput',
  '.cancel_order(',
  '.cancel_collection(',
]) forbidText(facade, value, 'mounted commerce owner bypass');

for (const [source, label, traitName, operations] of [
  [order, 'order owner contract', 'CheckoutOrderCompensationPort', ['compensate_checkout_order']],
  [payment, 'payment owner contract', 'CheckoutPaymentCompensationPort', ['compensate_checkout_payment']],
  [inventory, 'inventory owner contract', 'InventoryReservationIdentityPort', ['release_inventory_by_identity']],
]) {
  requireText(source, `trait ${traitName}`, label);
  for (const operation of operations) requireText(source, `async fn ${operation}(`, label);
}

requireText(orderNative, 'pub use rustok_order_ports::{', 'native compensation uses defining portable contract');
forbidText(orderNative, 'pub trait CheckoutOrderCompensationPort', 'single defining Order compensation trait');
requireText(facade, 'rustok_order_ports::CheckoutOrderCompensationPort', 'Commerce consumes portable contract');

for (const owner of ['rustok_payment', 'rustok_order', 'rustok_inventory']) {
  const suppressions = facade.match(new RegExp(`\\$owner != "${owner}"`, 'g')) ?? [];
  if (suppressions.length !== 2) {
    failures.push(`expected two compatibility-log suppressions for ${owner}, found ${suppressions.length}`);
  }
}

for (const marker of [
  'kind: error.kind',
  'code: error.code',
  'retryable: error.retryable',
  'formatter.write_str("redacted")',
  'tenant_id_shape',
  'correlation_id_shape',
  'owner_message_present',
  'owner_message_len',
]) requireText(facade, marker, 'bounded consumer error policy');

for (const marker of [
  'error = ?error',
  'internal_message = %error.message',
  'correlation_id = %context.correlation_id',
  'tenant_id = %context.tenant_id',
]) forbidText(facade, marker, 'raw mounted diagnostics');

for (const marker of [
  'self.compensate_payment(payment_port, tenant_id, actor_id, operation)',
  'self.compensate_order(order_port, tenant_id, actor_id, operation)',
  'self.release_remaining_reservations(tenant_id, operation)',
  'self.finish_compensation(tenant_id, operation.id, &lease_owner)',
  'CartService::settle_failed_checkout_in_tx(',
  'let message = compensation.to_string();',
  'mark_compensation_retryable(',
]) requireText(retained, marker, 'retained compensation flow');

const cancellationContract = read('crates/modules/rustok-order/ports/src/cancellation.rs');
const cancellationOwner = read('crates/modules/rustok-order/src/cancellation_transaction.rs');
const cancellationConsumer = read('crates/modules/rustok-commerce/src/services/order_cancellation.rs');
const cancellationParticipant = read('crates/modules/rustok-commerce/src/services/checkout_inventory_order_cancellation.rs');
const selection = read('apps/server/src/services/commerce_provider_runtime.rs');
const graph = read('crates/modules/rustok-commerce/src/graphql_runtime.rs');
for (const marker of [
  "trait LocalOrderCancellationEffect<T:",
  "trait LocalCheckoutOrderCompensationEffect<T:",
  "trait OrderCancellationTransactionPort<T:",
  "pub struct OrderCancellationScope",
  "validate_cancellation_order(",
]) requireText(cancellationContract, marker, 'portable transaction participant');
for (const marker of ["sea_orm", "OrderError"])
  forbidText(cancellationContract, marker, 'portable native dependency');
if (/\bDatabaseTransaction\b/.test(cancellationContract))
  failures.push('portable native dependency: DatabaseTransaction');
for (const marker of [
  "OrderService::new(",
  ".cancel_order_with_local_effect(",
  "validate_cancellation_order(",
]) requireText(cancellationOwner, marker, 'native owner transaction');
for (const marker of ["OrderService::new(", "OrderError", "in_process_order_cancellation_transaction_port("])
  forbidText(cancellationConsumer, marker, 'Commerce cancellation runtime bypass');
for (const marker of [
  "self.order_cancellation.as_deref()",
  ".read_for_cancellation(",
  "validate_cancellation_order(tenant_id, order_id, &order, false)",
  "owner.cancel(context.clone(), request, participant)",
  "validate_cancellation_order(tenant_id, order_id, &cancelled, true)",
]) requireText(cancellationConsumer, marker, 'selected cancellation and scope proof');
for (const marker of ["use rustok_order::", "InProcessCheckoutOrderCompensationPort", "OrderError"])
  forbidText(cancellationParticipant, marker, 'Commerce transaction participant native owner import');
requireText(selection, 'in_process_checkout_order_compensation_with_effect(', 'host-owned compensation construction');
requireText(selection, 'in_process_order_cancellation_transaction_port(', 'host-owned cancellation construction');
requireText(graph, 'selected_order_cancellation_from_context(ctx)', 'GraphQL selected cancellation');

if (failures.length > 0) {
  console.error('Checkout compensation owner-boundary verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log('✔ Checkout compensation is mounted through bounded owner adapters and the embedded Cart settlement contract');
