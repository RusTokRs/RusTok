#!/usr/bin/env node

import { readFileSync } from 'node:fs';

const root = new URL('../../', import.meta.url);
const source = readFileSync(
  new URL('crates/modules/rustok-order/src/services/order.rs', root),
  'utf8',
);

const failures = [];
const requireText = (value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};

for (const marker of [
  'async fn find_order_for_update_in_tx(',
  'async fn find_order_change_for_update_in_tx(',
  'async fn find_order_return_for_update_in_tx(',
  'DatabaseBackend::Postgres | DatabaseBackend::MySql',
  'DatabaseBackend::Sqlite',
  'query.lock_exclusive().one(txn).await?',
]) requireText(marker, 'order concurrency boundary');

for (const marker of [
  'find_order_for_update_in_tx(&txn, tenant_id, order_id).await?',
  'find_order_change_for_update_in_tx(txn, tenant_id, change_id).await?',
  'find_order_return_for_update_in_tx(txn, tenant_id, return_id).await?',
  'let txn = self.db.begin().await?',
  'active.update(&txn).await?',
  'txn.commit().await?',
]) requireText(marker, 'order concurrency transaction');

forbidText(
  'self.load_order_model_in_tx(&txn, tenant_id, order_id)',
  'order lifecycle must not use an unlocked order read',
);
forbidText(
  'active.update(&self.db)',
  'order state mutation must remain inside the lock transaction',
);

const cancellation = source.slice(
  source.indexOf('async fn cancel_order_inner<E>('),
  source.indexOf('async fn transition_order<F>('),
);
const lock = cancellation.indexOf('find_order_for_update_in_tx(&txn, tenant_id, order_id)');
const admit = cancellation.indexOf('admission.allows(&existing.status)');
const write = cancellation.indexOf('active.update(&txn)');
if (lock < 0 || admit <= lock || write <= admit) {
  failures.push('Order cancellation must check admission after locking and before writing');
}
requireText(
  'Self::CheckoutCompensation => matches!(status, STATUS_PENDING | STATUS_CONFIRMED)',
  'checkout compensation unpaid-only admission',
);

if (failures.length) {
  for (const failure of failures) console.error(failure);
  process.exit(1);
}
console.log('order lifecycle concurrency boundary: ok');
