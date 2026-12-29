#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (file) => readFileSync(new URL(file, root), 'utf8');
const failures = [];
const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};

const commerce = 'crates/modules/rustok-commerce/src/services/';
const flow = read(commerce + 'checkout_compensation_owner_ports.rs');
const journal = read(commerce + 'checkout_operation.rs');
const cart = read('crates/modules/rustok-cart/src/services/cart/checkout.rs');
const guard = read('crates/modules/rustok-cart/src/guarded_ports.rs');
const participant = read('crates/modules/rustok-cart/src/owner_ports.rs');
const contracts = read('crates/modules/rustok-cart/ports/src/checkout_transaction.rs');
const reservation = read(commerce + 'checkout_inventory_reservation_journal.rs');
for (const marker of ['CartCheckoutTransactionPort', 'CART_CHECKOUT_TRANSACTION_CLAIM', 'CartService::settle_failed_checkout_in_tx(', 'CartService::get_line_item_binding_in_tx(']) requireText(participant, marker, 'owner participant');
for (const marker of ['type Transaction: Sync', 'self.checkout != request', 'self.line.id != request.line_item_id', 'self.line.quantity != quantity', 'self.current_status != expected']) requireText(contracts, marker, 'defining portable proof');
for (const marker of ['read_checkout_line_in_tx(&txn, &context, request)', '.validate(', 'with_cart_transaction_port', 'require_plan_lease(&operation, lease_owner)?']) requireText(reservation, marker, 'fenced line binding');
forbidText(reservation, 'CartService::', 'no native Cart consumer');
forbidText(flow, 'CartService::', 'no native Cart consumer');

const settle = flow.slice(flow.indexOf('async fn finish_compensation('), flow.indexOf('fn inventory_context('));
for (const marker of [
  'mark_compensated_in_tx(&txn, tenant_id, operation_id, lease_owner.to_owned())',
  'port.settle_failed_checkout_in_tx(',
  'operation.tenant_id, request',
  'cart_id: operation.cart_id,',
  'checkout_operation_id: operation.id,',
  'proof.validate(operation.tenant_id, request)?',
  'CART_CHECKOUT_TRANSACTION_CLAIM',
  'txn.rollback().await',
  'txn.commit().await',
  'Checkout cart settlement was not accepted',
]) requireText(settle, marker, 'fenced Cart settlement');
if (!(settle.indexOf('.mark_compensated_in_tx(') < settle.indexOf('port.settle_failed_checkout_in_tx(')
  && settle.indexOf('port.settle_failed_checkout_in_tx(') < settle.indexOf('txn.commit().await'))) {
  failures.push('lease CAS must precede Cart settlement and both must precede commit');
}
for (const marker of ['CartCheckoutPort', 'guest_cart_token_from_context', 'cart::Entity', '%error', '?error']) {
  forbidText(settle, marker, 'no guest or Cart-storage bypass or raw owner errors');
}

const terminal = journal.slice(journal.indexOf('async fn mark_terminal_in_tx('), journal.indexOf('async fn cas_conflict('));
for (const marker of [
  'checkout_operation::Column::TenantId.eq(tenant_id)',
  'checkout_operation::Column::Id.eq(id)',
  'checkout_operation::Column::Status.eq(checked.expected.as_str())',
  'checkout_operation::Column::LeaseOwner.eq(lease_owner)',
  'checkout_operation::Column::LeaseExpiresAt.gt(now)',
  'update.exec(txn)',
  'self.get_in(txn, tenant_id, id)',
  'self.publish_admission_changed(txn, &operation, Some(admission.previous))',
]) requireText(terminal, marker, 'journal lease and tenant CAS');
forbidText(terminal, 'txn.commit()', 'no standalone commit');

const owner = cart.slice(cart.indexOf('pub(crate) async fn settle_failed_checkout_in_tx('), cart.indexOf('pub async fn release_checkout('));
for (const marker of [
  'load_cart_for_update_in_tx(txn, tenant_id, cart_id)',
  'if previous == Some(CartStatus::CheckingOut)',
  'CartStatus::Active.as_str()',
  'cart.update(txn)',
]) requireText(owner, marker, 'Cart-owned state transition');
for (const marker of ['verify_guest_cart_token', 'authorize_guest_cart(context, &cart)?', 'self.authorize_cart(&context, request.cart_id).await?']) {
  requireText(guard, marker, 'storefront token guard');
}
forbidText(guard, 'settle_failed_checkout_in_tx', 'no privileged settlement in buyer adapters');

if (failures.length > 0) {
  console.error('Checkout Cart settlement verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}
console.log('✔ Cart settlement is owner-scoped, lease-fenced, and separate from buyer token admission');
