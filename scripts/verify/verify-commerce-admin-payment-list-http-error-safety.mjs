#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');


const source = read('crates/modules/rustok-commerce/src/controllers/admin/payments_owner_reads.rs');
const failures = [];
const need = (content, marker, label) => { if (!content.includes(marker)) failures.push(`${label}: missing ${marker}`); };
const forbid = (content, marker, label) => { if (content.includes(marker)) failures.push(`${label}: forbidden ${marker}`); };
const block = (name, next) => {
  const start = source.indexOf(name), end = source.indexOf(next, start + name.length);
  if (start < 0 || end < 0) { failures.push(`cannot isolate ${name}`); return ''; }
  return source.slice(start, end);
};
const readPolicy = block('fn payment_read_error_policy(', 'fn payment_command_error_policy(');
const commandPolicy = block('fn payment_command_error_policy(', 'fn map_payment_read_error(');
for (const policy of [readPolicy, commandPolicy]) {
  for (const marker of ['PortErrorKind::Validation', 'PortErrorKind::NotFound', 'PortErrorKind::Conflict',
    'PortErrorKind::Forbidden', 'PortErrorKind::Unavailable', 'PortErrorKind::Timeout', 'PortErrorKind::InvariantViolation',
    '"commerce_admin_not_found"', '"commerce_admin_payment_invalid"', '"commerce_admin_payment_state_conflict"',
    '"commerce_admin_payment_storage_unavailable"']) need(policy, marker, 'typed static HTTP policy');
}
for (const marker of [
  '"payment.refund_reserved_reconciliation_required"', '"payment.refund_reserved_provider_unavailable"',
  '"commerce_admin_refund_reconciliation_required"', '"commerce_admin_refund_provider_unavailable"',
  '"commerce_admin_payment_provider_invalid_response"', '"commerce_admin_payment_reconciliation_required"',
  '"commerce_admin_payment_provider_not_configured"', '"commerce_admin_payment_provider_unavailable"',
  'StatusCode::BAD_GATEWAY', 'Refund remains reserved while the provider outcome is reconciled',
  'Refund remains reserved and the provider operation may be retried safely',
]) need(commandPolicy, marker, 'typed command and reserved-refund policy');
for (const [start, end, owner, identity] of [
  ['fn map_payment_read_error(', 'pub(super) fn map_payment_command_error(', 'ADMIN_PAYMENT_READ_OWNER', 'resource_id_present'],
  ['pub(super) fn map_payment_command_error(', 'fn map_refund_command_error(', 'ADMIN_PAYMENT_COMMAND_OWNER', 'collection_id_non_nil'],
  ['fn map_refund_command_error(', '#[utoipa::path(', 'ADMIN_REFUND_COMMAND_OWNER', 'refund_id_present'],
]) {
  const mapper = block(start, end);
  for (const marker of [owner, identity, 'tenant_id_non_nil', 'actor_id_non_nil', 'operation,',
    'owner_code_length = error.code.chars().count()', 'retryable = error.retryable', 'error_kind',
    'public_code = code', 'status = %status', 'HttpError::new(status, code, message).with_retryable(error.retryable)'])
    need(mapper, marker, start);
  for (const marker of ['error.message', 'error = ?error', 'owner_code = %error.code', 'error.to_string()',
    'tenant_id = %tenant_id', 'actor_id = %actor_id', 'collection_id = %collection_id', 'refund_id = %refund_id'])
    forbid(mapper, marker, 'raw owner diagnostic');
}
for (const [operation, next, call, permission, proof] of [
  ['list_payment_collections', 'show_payment_collection', 'list_payment_collection_projections', 'PAYMENTS_READ', 'validate_payment_collection_projection_page'],
  ['show_payment_collection', 'authorize_payment_collection', 'read_payment_collection_projection', 'PAYMENTS_READ', 'validate_payment_collection_projection_response'],
  ['authorize_payment_collection', 'capture_payment_collection', 'authorize_payment_collection', 'PAYMENTS_UPDATE', 'require_command_idempotency_key'],
  ['capture_payment_collection', 'cancel_payment_collection', 'capture_payment_collection', 'PAYMENTS_UPDATE', 'require_command_idempotency_key'],
  ['cancel_payment_collection', 'create_refund', 'cancel_payment_collection', 'PAYMENTS_UPDATE', 'require_command_idempotency_key'],
  ['create_refund', 'list_refunds', 'create_refund', 'PAYMENTS_UPDATE', 'refund_creation_key'],
  ['list_refunds', 'show_refund', 'list_refund_projections', 'PAYMENTS_READ', 'validate_refund_projection_page'],
  ['show_refund', 'complete_refund', 'read_refund_projection', 'PAYMENTS_READ', 'validate_refund_projection_response'],
  ['complete_refund', 'cancel_refund', 'complete_refund', 'PAYMENTS_UPDATE', 'require_command_idempotency_key'],
  ['cancel_refund', null, 'cancel_refund', 'PAYMENTS_UPDATE', 'require_command_idempotency_key'],
]) {
  const route = block(`pub async fn ${operation}(`, next ? `pub async fn ${next}(` : 'fn refund_creation_key(');
  for (const marker of [`Permission::${permission}`, `operation = "${operation}"`, `.${call}(`, proof, 'admin_payment_context(',
    permission === 'PAYMENTS_READ' ? 'map_payment_read_error(' : operation.includes('refund') ? 'map_refund_command_error(' : 'map_payment_command_error('])
    need(route, marker, operation);
}
for (const marker of ['PaymentService::new', 'PaymentOrchestrationService::new', 'payments_legacy', 'error.to_string()', 'error.message'])
  forbid(source, marker, 'native fallback or owner text leak');

const service = read('crates/modules/rustok-payment/src/services/payment.rs');
for (const marker of ['input.per_page.clamp(1, 100)', 'payment_collection::Column::TenantId.eq(tenant_id)',
  'Self::normalize_collection_status_filter(&status)?', 'payment_collection::Column::OrderId.eq(order_id)',
  'payment_collection::Column::CartId.eq(cart_id)', 'payment_collection::Column::CustomerId.eq(customer_id)',
  'query.clone().count(&self.db).await?', 'items.push(self.build_response(row).await?);'])
  need(service, marker, 'native owner pagination and filter semantics');

if (failures.length) {
  console.error('Commerce admin Payment selected-port error safety verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}
console.log('✔ Admin Payment routes use selected typed owner ports and bounded static diagnostics');
