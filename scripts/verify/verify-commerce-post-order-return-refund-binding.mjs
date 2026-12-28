#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');

const postOrder = read(
  'crates/modules/rustok-commerce/src/services/post_order.rs',
);
const valuation = read(
  'crates/modules/rustok-commerce/src/services/return_refund_value.rs',
);
const portableHistory = read('crates/modules/rustok-fulfillment/ports/src/lifecycle_read.rs');
const mounted = read(
  'crates/modules/rustok-commerce/src/services/return_decision_owner_orchestration.rs',
);
const payment = read(
  'crates/modules/rustok-payment/src/services/payment.rs',
);
const failures = [];

const requireText = (content, value, label) => {
  if (!content.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (content, value, label) => {
  if (content.includes(value)) failures.push(`${label}: forbidden ${value}`);
};

const refundStart = mounted.indexOf('    async fn create_refund_for_return(');
const refundEnd = mounted.indexOf('    async fn read_order_shipments(', refundStart);
if (refundStart < 0 || refundEnd < 0) {
  failures.push('selected return refund method: unable to isolate source block');
}
const refund = refundStart >= 0 && refundEnd >= 0
  ? mounted.slice(refundStart, refundEnd)
  : '';

for (const [value, label] of [
  ['let collection = match input.payment_collection_id {', 'explicit/implicit collection split'],
  ['.read_payment_collection_projection(', 'explicit selected collection owner read'],
  ['validate_return_payment_collection_order(', 'explicit order-binding validation'],
  ['collection.id != id', 'exact explicit collection identity'],
  ['collection.tenant_id != tenant_id', 'exact payment tenant'],
  ['status: Some("captured".to_string())', 'implicit captured-only selection'],
  ['order_id: Some(order_id)', 'implicit order-scoped selection'],
  ['.refund_commands', 'selected Payment refund execution'],
  ['.create_refund(', 'selected Payment refund command'],
  ['validate_return_quantities_were_shipped(', 'bounded shipment proof before Payment'],
  ['refund.payment_collection_id != collection_id', 'exact selected response collection'],
]) requireText(refund, value, label);

for (const value of ['Some(id) => id,', 'PaymentOrchestrationService::new(', 'OrderService::new(']) {
  forbidText(refund, value, 'raw owner bypass');
}
for (const value of ['PostOrderOrchestrationService', 'OrderService::new(', 'PaymentService::new(', 'rustok_fulfillment::']) {
  forbidText(postOrder, value, 'retired native executor');
  forbidText(mounted, value, 'selected executor cannot construct a native owner');
}
requireText(mounted, 'fulfillment_reads: Arc<dyn FulfillmentReadPort>', 'selected shipment reader');
requireText(mounted, 'read_return_shipment_history(', 'shared selected shipment proof');
requireText(valuation, 'read_complete_order_shipment_history(', 'return uses public complete history proof');
for (const marker of [
  '.list_fulfillment_projections(',
  'response.total != total',
  '!shipment_ids.insert(shipment.id)',
  '!item_ids.insert(item.id)',
  'shipment.tenant_id != tenant_id',
  'shipment.order_id != order_id',
  'shipment.items.len() > MAX_SHIPMENT_STOCK_ITEMS',
]) requireText(portableHistory, marker, 'complete scoped shipment proof');
const preflight = mounted.indexOf('let fulfillment_history = if action == "refund"');
const create = mounted.indexOf('.create_return(', preflight);
if (preflight < 0 || create <= preflight) failures.push('withdrawn shipment reader must refuse before creating a return');

for (const [value, label] of [
  ['fn validate_return_payment_collection_order(', 'binding helper'],
  ['collection_order_id != Some(order_id)', 'exact target-order check'],
  ['payment collection {collection_id} is not attached to order {order_id}', 'bounded validation message'],
  ['explicit_refund_collection_must_be_attached_to_target_order', 'binding regression test'],
]) requireText(mounted, value, label);

for (const [value, label] of [
  ['pub async fn get_collection(', 'Payment collection owner read'],
  ['filter(entities::payment_collection::Column::TenantId.eq(tenant_id))', 'Payment tenant isolation'],
  ['pub async fn attach_order_to_collection(', 'collection attachment lifecycle'],
  ['existing_order_id != order_id', 'immutable conflicting order binding'],
]) requireText(payment, value, label);

if (failures.length > 0) {
  console.error('Commerce post-order return refund binding verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '✔ selected Commerce return refunds validate payment collection ownership and selected shipment history before execution',
);
