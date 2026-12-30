#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');
const source = read('crates/modules/rustok-commerce/src/graphql/mutations/reconciliation.rs');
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
  forbidText(value, 'refund reconciliation public boundary');
}

for (const [value, label] of [
  ['ErrorExtensions', 'GraphQL extension support'],
  ['fn reconciliation_graphql_error(error: PortError)', 'bounded public port mapper'],
  ['extensions.set("code", code)', 'stable code extension'],
  ['error.retryable && code != "PAYMENT_RECONCILIATION_REQUIRED"', 'unknown outcome cannot auto-retry'],
  ['PortErrorKind::Validation', 'validation mapping'],
  ['PortErrorKind::NotFound', 'resource mapping'],
  ['PortErrorKind::Conflict', 'transition mapping'],
  ['PortErrorKind::Unavailable | PortErrorKind::Timeout', 'temporary mapping'],
  ['"payment.provider_outcome_unknown"', 'unknown owner outcome'],
  ['"payment.refund_reserved_reconciliation_required"', 'reserved refund reconciliation'],
  ['"payment.provider_not_configured"', 'configuration mapping'],
  ['"PAYMENT_RECONCILIATION_REQUEST_INVALID"', 'validation code'],
  ['"PAYMENT_RESOURCE_NOT_FOUND"', 'resource code'],
  ['"PAYMENT_RECONCILIATION_STATE_CONFLICT"', 'state conflict code'],
  ['"PAYMENT_RECONCILIATION_TEMPORARILY_UNAVAILABLE"', 'temporary code'],
  ['"PAYMENT_RECONCILIATION_REQUIRED"', 'reconciliation code'],
  ['"PAYMENT_CONFIGURATION_ERROR"', 'configuration code'],
  ['.refund_command_port()', 'selected Payment owner'],
  ['.retry_refund_provider(context, RetryRefundProviderRequest { refund_id })', 'public retry contract'],
  ['refund.id != refund_id || refund.tenant_id != tenant_id', 'exact selected response identity'],
  ['async fn retry_refund_provider(', 'mutation preservation'],
]) {
  requireText(value, label);
}
for (const value of ['rustok_payment::', 'PaymentService::new', 'PaymentProviderOperationJournal', 'PaymentOrchestrationError', 'error.message']) {
  // The test explicitly checks its redacted GraphQL message; only inspect runtime.
  if (value === 'error.message') {
    if (source.split('#[cfg(test)]')[0].includes(value)) failures.push('runtime exposes raw owner message');
  } else {
    forbidText(value, 'refund reconciliation must remain public-port only');
  }
}

if (failures.length > 0) {
  console.error('Commerce GraphQL refund reconciliation error safety verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '✔ Commerce GraphQL refund reconciliation exposes stable public envelopes with non-retryable unknown-outcome handling',
);
