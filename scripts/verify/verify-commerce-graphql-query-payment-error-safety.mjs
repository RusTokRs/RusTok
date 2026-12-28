#!/usr/bin/env node

import { readOwnerPortSource } from "./lib/order-payment-port-source.mjs";
import { readFileSync, existsSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const readDirect = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');
const read = (file) => readOwnerPortSource(readDirect, file);
const failures = [];

const paths = {
  query: 'crates/modules/rustok-commerce/src/graphql/query.rs',
  safeSource: 'crates/modules/rustok-commerce/src/graphql/safe_query/source.rs',
  boundary: 'crates/modules/rustok-commerce/src/graphql/safe_query/query_error_boundary.rs',
  proof: 'crates/modules/rustok-payment/ports/src/read_proof.rs',
  graphqlRuntime: 'crates/modules/rustok-commerce/src/graphql_runtime.rs',
  hostComposition: 'apps/server/src/services/commerce_provider_runtime.rs',
  paymentRuntime: 'crates/modules/rustok-commerce/src/graphql_runtime/payment_reads.rs',
  paymentLib: 'crates/modules/rustok-payment/src/lib.rs',
  adminRead: 'crates/modules/rustok-payment/src/admin_read.rs',
  orderRead: 'crates/modules/rustok-payment/src/order_read.rs',
  cartRead: 'crates/modules/rustok-payment/src/cart_read.rs',
  ownerService: 'crates/modules/rustok-payment/src/services/payment.rs',
  plan: 'crates/modules/rustok-commerce/docs/implementation-plan.md',
  evidence:
    'crates/modules/rustok-commerce/contracts/evidence/graphql-query-payment-error-safety-source-review.json',
  document: 'crates/modules/rustok-commerce/docs/graphql-query-payment-error-safety.md',
};

const sources = Object.fromEntries(
  Object.entries(paths).map(([key, relativePath]) => [key, read(relativePath)]),
);
const evidence = JSON.parse(sources.evidence);

const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const countText = (source, value) => source.split(value).length - 1;

const removedShim = 'crates/modules/rustok-commerce/src/graphql/safe_query/source/rustok_payment_shim.rs';
if (existsSync(new URL(removedShim, root))) failures.push('retired Payment GraphQL shim still exists');
for (const marker of [
  'find_reusable_collection_by_cart(context.clone(), request.clone())',
  'find_latest_collection_by_order(', 'read_payment_collection_projection(',
  'list_payment_collection_projections(', 'read_refund_projection(', 'list_refund_projections(',
  'list_refunds_by_order(', 'payment_read_runtime_from_context(ctx)', 'payment_query_context(',
  'validate_latest_payment_collection_response', 'validate_payment_collection_projection_page',
  'validate_payment_collection_projection_response', 'validate_payment_order_refund_page',
  'validate_refund_projection_page', 'validate_refund_projection_response',
  'validate_storefront_reusable_payment_collection',
  'Err(error) if error.kind == rustok_api::PortErrorKind::NotFound',
]) requireText(sources.query, marker, `${paths.query}: direct selected Payment projection`);
for (const forbidden of ['PaymentService::new', 'rustok_payment::error::PaymentError']) forbidText(sources.query, forbidden, 'GraphQL must not re-enter native Payment');
for (const forbidden of ['rustok_payment_shim', 'as rustok_payment']) forbidText(sources.safeSource, forbidden, 'removed Payment shim alias');
requireText(sources.safeSource, 'include!("../query.rs");', 'mounted query source');
for (const marker of [
  'payment_query_port_error(', 'PAYMENT_REQUEST_INVALID', 'PAYMENT_RESOURCE_NOT_FOUND',
  'PAYMENT_STATE_CONFLICT', 'PAYMENT_TEMPORARILY_UNAVAILABLE',
  'PAYMENT_RECONCILIATION_REQUIRED', 'PAYMENT_CONFIGURATION_ERROR',
  'owner_code_length = error.code.chars().count()', 'let retryable = error.retryable',
  'log_payment_read_error!(tracing::Level::ERROR)', 'log_payment_read_error!(tracing::Level::WARN)',
]) requireText(sources.boundary, marker, 'bounded typed Payment error');
const paymentMapper = sources.boundary.slice(sources.boundary.indexOf('pub(crate) fn payment_query_port_error('),sources.boundary.indexOf('impl From<BoundaryError> for Error'));
for (const forbidden of ['error.message', 'error.to_string()', 'error = ?error', 'error = %error', 'owner_code =', 'correlation_id = %context']) forbidText(paymentMapper, forbidden, 'no raw Payment owner diagnostics');

for (const marker of [
  'pub struct CommercePaymentReadRuntime', 'admin_reads: PaymentAdminReadRuntime',
  'order_reads: PaymentOrderReadRuntime', 'cart_reads: PaymentCartReadRuntime',
  'pub fn admin_read_port(&self)', 'pub fn order_read_port(&self)', 'pub fn cart_read_port(&self)',
  'host.shared_get::<Option<PaymentAdminRead>>()',
  'host.shared_get::<Option<PaymentOrderRead>>()',
  'host.shared_get::<Option<PaymentCartRead>>()',
  'PaymentCommerceBinding', 'selected_payment_read_runtime_from_host', 'payment_read_runtime_from_context',
  'ctx.data_opt::<GraphqlRuntimeInputs>()',
]) requireText(sources.paymentRuntime, marker, 'portable optional Payment read selection');
for (const forbidden of ['in_process(', 'task_local!', 'DatabaseConnection', 'rustok_payment::']) forbidText(sources.paymentRuntime, forbidden, 'Payment consumer must not construct local authority');
for (const marker of ['selected_payment_read_runtime_from_host(inputs.host())', 'payment_read_runtime: CommercePaymentReadRuntime', 'payment_read_runtime_from_context(ctx)']) requireText(sources.graphqlRuntime, marker, 'mounted direct selection');
for (const forbidden of ['scope_current_payment_reads', 'payment_read_runtime_for_current_graphql_scope']) forbidText(sources.graphqlRuntime, forbidden, 'obsolete task-local bridge');
for (const kind of ['Admin', 'Cart', 'Order']) {
  requireText(sources.hostComposition, `rustok_payment_ports::Payment${kind}ReadRuntime`, 'portable host runtime');
  requireText(sources.hostComposition, `rustok_payment::in_process_payment_${kind.toLowerCase()}_read_port(`, 'host native owner factory');
}
requireText(sources.hostComposition, 'host.with_shared_value(selected).with_shared_value(runtime)', 'host publishes authoritative optional slot');
for (const [source, type, validator] of [
  [sources.adminRead,'PaymentAdminReadPort','validate_payment_collection_projection_page'],
  [sources.cartRead,'PaymentCartReadPort','validate_reusable_payment_collection_response'],
  [sources.orderRead,'PaymentOrderReadPort','validate_payment_order_refund_page'],
]) {
  requireText(source, `pub trait ${type}`, 'existing defining port');
  requireText(source, validator, 'native producer uses shared proof');
  forbidText(source, 'error = ?error', 'raw owner debug');
  forbidText(source, 'error = %error', 'raw owner display');
}
for (const marker of ['validate_payment_collection_projection_response','validate_payment_order_refund_page','response.order_id == request.order_id','distinct_non_nil','row.tenant_id == tenant']) requireText(sources.proof,marker,'portable projection proof');
for (const marker of ['pub struct PaymentService','pub async fn find_reusable_collection_by_cart(', 'pub async fn find_latest_collection_by_order(', 'pub async fn list_refunds(']) requireText(sources.ownerService,marker,'preserved native owner');

const expectedSourceContract = {
  query_resolver_source_changed: false,
  payment_owner_service_preserved: true,
  payment_owner_read_methods_preserved: true,
  payment_success_dtos_preserved: true,
  graphql_concrete_payment_service_removed: true,
  payment_admin_read_port_reused: true,
  payment_order_read_port_reused: true,
  payment_cart_read_port_added: true,
  graphql_payment_runtime_scoped: true,
  host_shared_owner_runtimes_preferred: true,
  embedded_in_process_owner_fallback_retained: true,
  trusted_actor_channel_locale_propagated: true,
  typed_port_error_retained_to_transport: true,
  payment_collection_not_found_branch_preserved: true,
  refund_not_found_branch_preserved: true,
  owner_error_display_used_for_public_response: false,
  complete_payment_error_public: false,
  provider_or_validation_content_public: false,
  structural_payment_error_policy_preserved: true,
  unavailable_retryable: true,
  other_retryable: false,
  complete_payment_error_logged: false,
  provider_or_validation_content_logged: false,
  owner_detail_shape_length_logged: true,
  operation_and_correlation_logged: true,
  diagnostic_debug_redacted: true,
  technical_error_severity_preserved: true,
  ordinary_rejection_warning_severity_preserved: true,
  admin_read_raw_owner_debug_removed: true,
  graphql_fields_or_dtos_changed: false,
  payment_owner_contract_changed: true,
  commerce_ffa_status_changed: false,
  commerce_fba_status_changed: false,
  payment_ffa_status_changed: false,
  payment_fba_status_changed: false,
  broad_ecommerce_cleanup_closed: false,
  runtime_evidence_claimed: false,
};
for (const [key, expected] of Object.entries(expectedSourceContract)) {
  if (evidence.source_contract?.[key] !== expected) {
    failures.push(`${paths.evidence}: source_contract.${key} must be ${expected}`);
  }
}

for (const [key, expected] of Object.entries({
  validation_public_code: 'PAYMENT_REQUEST_INVALID',
  not_found_public_code: 'PAYMENT_RESOURCE_NOT_FOUND',
  conflict_public_code: 'PAYMENT_STATE_CONFLICT',
  unavailable_public_code: 'PAYMENT_TEMPORARILY_UNAVAILABLE',
  reconciliation_public_code: 'PAYMENT_RECONCILIATION_REQUIRED',
  configuration_public_code: 'PAYMENT_CONFIGURATION_ERROR',
})) {
  if (evidence.source_contract?.[key] !== expected) {
    failures.push(`${paths.evidence}: source_contract.${key} must be ${expected}`);
  }
}

for (const key of [
  'tests_run',
  'verifiers_run',
  'cargo_run',
  'format_run',
  'mounted_graphql_run',
  'workflow_checks_run',
  'ci_run',
  'compile_proven',
  'runtime_proven',
  'remote_adapter_proven',
]) {
  if (evidence.validation?.[key] !== false) {
    failures.push(`${paths.evidence}: validation.${key} must remain false`);
  }
}
if (!Array.isArray(evidence.execution) || evidence.execution.length !== 0) {
  failures.push(`${paths.evidence}: execution must remain empty`);
}

for (const marker of [
  '# Commerce GraphQL payment query owner-port and error safety',
  'Status: `source_closed_unvalidated`',
  'direct selected public Payment projections',
  '`CommercePaymentReadRuntime`',
  '`PAYMENT_TEMPORARILY_UNAVAILABLE`',
  '`PAYMENT_RECONCILIATION_REQUIRED`',
  'The broad Commerce topology P0 remains open',
  'Historical source status',
]) requireText(sources.document, marker, `${paths.document}: truthful source contract`);

requireText(
  sources.plan,
  '- [ ] Move remaining mounted Commerce REST/GraphQL construction of Product, Order,',
  `${paths.plan}: broad topology remains open`,
);
requireText(
  sources.plan,
  'Payment, and Fulfillment concrete services behind host-composed owner ports.',
  `${paths.plan}: broad topology continuation`,
);

if (failures.length > 0) {
  console.error('Commerce GraphQL payment owner-read verification failed:');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  'Commerce GraphQL Payment reads are source-routed through typed owner ports with bounded envelopes',
);
