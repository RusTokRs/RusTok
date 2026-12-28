#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');
const source = read('crates/modules/rustok-commerce/src/graphql/mutations/fulfillment.rs');
const failures = [];

const requireText = (value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};

for (const value of [
  'async_graphql::Error::new(err.to_string())',
  'async_graphql::Error::new(error.to_string())',
  'FieldError::new(err.to_string())',
  'FieldError::new(error.to_string())',
  'async_graphql::Error::new(format!("{error}"))',
]) {
  forbidText(value, 'fulfillment mutation public boundary');
}

for (const [value, label] of [
  ['ErrorExtensions', 'GraphQL extension support'],
  ['fn public_fulfillment_graphql_error(', 'public envelope constructor'],
  ['fn order_port_error_envelope(', 'selected Order envelope mapper'],
  ['fn payment_port_error_envelope(', 'selected Payment envelope mapper'],
  ['fn post_order_graphql_error(', 'post-order logger'],
  ['tenant_id_non_nil = !tenant_id.is_nil()', 'bounded tenant shape'],
  ['resource_id_non_nil = !resource_id.is_nil()', 'bounded resource shape'],
  ['operation,', 'operation logging'],
  ['extensions.set("code", code)', 'stable code extension'],
  ['extensions.set("retryable", retryable)', 'retryability extension'],
  ['PostOrderOrchestrationError::OwnerPort { owner, error }', 'selected owner mapping'],
  ['"rustok_payment" => payment_port_error_envelope(error)', 'selected Payment mapping'],
  ['_ => order_port_error_envelope(error)', 'selected Order mapping'],
  ['PostOrderOrchestrationError::Validation(_)', 'post-order validation mapping'],
  ['"ORDER_REQUEST_INVALID"', 'order validation code'],
  ['"ORDER_RESOURCE_NOT_FOUND"', 'order resource code'],
  ['"ORDER_STATE_CONFLICT"', 'order conflict code'],
  ['"ORDER_TEMPORARILY_UNAVAILABLE"', 'order temporary code'],
  ['"ORDER_OPERATION_FAILED"', 'order fallback code'],
  ['"PAYMENT_REQUEST_INVALID"', 'payment validation code'],
  ['"PAYMENT_RESOURCE_NOT_FOUND"', 'payment resource code'],
  ['"PAYMENT_STATE_CONFLICT"', 'payment conflict code'],
  ['"PAYMENT_TEMPORARILY_UNAVAILABLE"', 'payment temporary code'],
  ['"PAYMENT_OPERATION_FAILED"', 'payment invariant code'],
  ['"POST_ORDER_REQUEST_INVALID"', 'post-order validation code'],
]) {
  requireText(value, label);
}

for (const operation of [
  'create_storefront_order_return',
  'apply_order_change',
  'create_order_return_decision',
  'complete_order_return',
]) {
  requireText(`"${operation}"`, `${operation} operation mapping`);
}

for (const mutation of [
  'async fn create_storefront_order_return(',
  'async fn mark_order_paid(',
  'async fn ship_order(',
  'async fn deliver_order(',
  'async fn cancel_order(',
  'async fn create_order_change(',
  'async fn apply_order_change(',
  'async fn cancel_order_change(',
  'async fn create_order_return(',
  'async fn create_order_return_decision(',
  'async fn complete_order_return(',
  'async fn cancel_order_return(',
]) {
  requireText(mutation, `${mutation} mutation preservation`);
}

for (const retired of ['OrderError::', 'PaymentError::', 'PaymentOrchestrationError::', 'order_mutation_graphql_error(', 'error = ?error']) {
  forbidText(retired, 'retired raw owner error path');
}
for (const mapper of ['fn order_port_error_envelope(', 'fn payment_port_error_envelope(']) {
  const a = source.indexOf(mapper);
  const b = source.indexOf("\nfn ", a + mapper.length);
  const block = source.slice(a, b < 0 ? undefined : b);
  for (const kind of ['Validation', 'NotFound', 'Conflict', 'Unavailable', 'Timeout', 'InvariantViolation', 'Forbidden']) {
    if (!block.includes(`PortErrorKind::${kind}`)) failures.push(`${mapper}: missing ${kind}`);
  }
}
const postOrderMapperCalls = source.match(/post_order_graphql_error\(/g) ?? [];
if (postOrderMapperCalls.length !== 4) {
  failures.push(`expected post-order mapper definition plus three calls, found ${postOrderMapperCalls.length}`);
}

if (failures.length > 0) {
  console.error('Commerce GraphQL fulfillment error safety verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '✔ Commerce GraphQL fulfillment mutations expose stable order/payment/post-order envelopes with internal structured logs',
);
