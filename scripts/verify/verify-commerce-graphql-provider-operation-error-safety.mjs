#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');
const source = read('crates/modules/rustok-commerce/src/graphql/mutations/provider_operations.rs');
const failures = [];

const requireText = (value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};

for (const value of [
  'async_graphql::Error::new(error.to_string())',
  'async_graphql::Error::new(err.to_string())',
  'FieldError::new(error.to_string())',
  'async_graphql::Error::new(format!("{error}"))',
]) {
  forbidText(value, 'provider operation public boundary');
}

for (const [value, label] of [
  ['ErrorExtensions', 'GraphQL extension support'],
  ['fn public_provider_graphql_error(', 'public envelope constructor'],
  ['fn payment_command_error_envelope(', 'typed Payment owner mapper'],
  ['fn fulfillment_command_error_envelope(', 'typed Fulfillment owner mapper'],
  ['fn payment_provider_graphql_error(', 'Payment provider logger'],
  ['fn fulfillment_owner_graphql_error(', 'Fulfillment owner logger'],
  ['tenant_id_non_nil = !tenant_id.is_nil()', 'bounded tenant logging'],
  ['resource_id_non_nil = !resource_id.is_nil()', 'bounded resource logging'],
  ['owner_code_length = error.code.chars().count()', 'bounded owner code logging'],
  ['operation,', 'operation logging'],
  ['extensions.set("code", code)', 'stable code extension'],
  ['extensions.set("retryable", retryable)', 'retryability extension'],
  ['PortErrorKind::Validation', 'typed validation mapping'],
  ['PortErrorKind::NotFound', 'typed not-found mapping'],
  ['PortErrorKind::Conflict', 'typed conflict mapping'],
  ['PortErrorKind::Unavailable | PortErrorKind::Timeout', 'typed unavailable mapping'],
  ['PortErrorKind::InvariantViolation', 'typed reconciliation mapping'],
  ['PortErrorKind::Forbidden', 'typed refusal mapping'],
  ['"payment.provider_outcome_unknown"', 'unknown payment outcome'],
  ['"payment.provider_not_configured"', 'payment configuration error'],
  ['"fulfillment.reconciliation_required"', 'retained fulfillment reconciliation outcome'],
  ['"PAYMENT_REQUEST_INVALID"', 'payment validation code'],
  ['"PAYMENT_RESOURCE_NOT_FOUND"', 'payment resource code'],
  ['"PAYMENT_STATE_CONFLICT"', 'payment conflict code'],
  ['"PAYMENT_TEMPORARILY_UNAVAILABLE"', 'payment temporary code'],
  ['"PAYMENT_RECONCILIATION_REQUIRED"', 'payment reconciliation code'],
  ['"PAYMENT_CONFIGURATION_ERROR"', 'payment configuration code'],
  ['"FULFILLMENT_REQUEST_INVALID"', 'fulfillment validation code'],
  ['"FULFILLMENT_RESOURCE_NOT_FOUND"', 'fulfillment resource code'],
  ['"FULFILLMENT_STATE_CONFLICT"', 'fulfillment conflict code'],
  ['"FULFILLMENT_TEMPORARILY_UNAVAILABLE"', 'fulfillment temporary code'],
  ['"FULFILLMENT_RECONCILIATION_REQUIRED"', 'fulfillment reconciliation code'],
  ['"ORDER_RESOURCE_NOT_FOUND"', 'fulfillment order code'],
]) {
  requireText(value, label);
}

for (const operation of [
  'authorize_payment_collection',
  'capture_payment_collection',
  'cancel_payment_collection',
  'create_refund',
  'complete_refund',
  'cancel_refund',
  'create_fulfillment',
  'ship_fulfillment',
  'deliver_fulfillment',
  'reopen_fulfillment',
  'reship_fulfillment',
  'cancel_fulfillment',
]) {
  requireText(`"${operation}"`, `${operation} operation mapping`);
  requireText(`async fn ${operation}(`, `${operation} mutation preservation`);
}

for (const value of [
  'FulfillmentOrchestrationError::', 'FulfillmentError::', 'tenant_id = %tenant_id',
  'resource_id = %resource_id', 'error.message', 'error = ?error',
]) forbidText(value, 'no native fulfillment error or peer diagnostic payload');
const paymentMapperCalls = source.match(/payment_provider_graphql_error\(/g) ?? [];
if (paymentMapperCalls.length !== 7) {
  failures.push(`expected payment mapper definition plus six calls, found ${paymentMapperCalls.length}`);
}
const fulfillmentMapperCalls = source.match(/fulfillment_owner_graphql_error\(/g) ?? [];
if (fulfillmentMapperCalls.length !== 8) {
  failures.push(`expected fulfillment mapper definition plus seven calls, found ${fulfillmentMapperCalls.length}`);
}

if (failures.length > 0) {
  console.error('Commerce GraphQL provider operation error safety verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '✔ Commerce GraphQL payment and fulfillment provider operations expose stable public envelopes with internal structured logs',
);
