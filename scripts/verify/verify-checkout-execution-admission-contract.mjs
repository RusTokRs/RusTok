#!/usr/bin/env node

import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { maskRustNonCode } from './native-module-layout.mjs';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const failures = [];
const read = (relativePath) => {
  try {
    return readFileSync(new URL(relativePath, root), 'utf8');
  } catch {
    failures.push(`${relativePath}: source file is missing`);
    return '';
  }
};

const requireText = (content, value, label) => {
  if (!content.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (content, value, label) => {
  if (content.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const countText = (content, value) => content.split(value).length - 1;

// --- checkout-owned admission record (commerce) ---------------------------
// The contract has two halves: the checkout journal owns the level and its
// generation plus the park-time invalidation, the payment claim gate enforces
// them in one conditional write and records bounded refusals.
const migration = read(
  'crates/modules/rustok-commerce/src/migrations/m20261007_000012_add_checkout_operation_admission.rs',
);
requireText(
  migration,
  'ck_checkout_operations_execution_admission',
  'admission level constraint',
);
requireText(
  migration,
  "CHECK (execution_admission IN ('open', 'settling', 'closed'))",
  'bounded admission vocabulary',
);
requireText(migration, 'CHECK (admission_epoch > 0)', 'positive admission epoch');
requireText(migration, 'SET execution_admission = CASE', 'pre-existing row backfill');
requireText(migration, "'compensation_required',", 'settling status vocabulary');
requireText(migration, 'THEN \'settling\'', 'settling backfill level');
requireText(migration, "THEN 'closed'", 'closed backfill level');

const entity = read('crates/modules/rustok-commerce/src/entities/checkout_operation.rs');
requireText(entity, '    pub execution_admission: String,', 'checkout operation entity level');
requireText(entity, '    pub admission_epoch: i64,', 'checkout operation entity epoch');

const journal = read('crates/modules/rustok-commerce/src/services/checkout_operation.rs');
requireText(journal, 'ProviderExecutionAdmission', 'shared typed admission level');
forbidText(journal, 'pub enum CheckoutExecutionAdmission {', 'duplicate admission vocabulary');
requireText(
  journal,
  '.read_cart_checkout_identity(context, ReadCartCheckoutIdentityRequest { cart_id })',
  'initial checkout binding uses the tenant-scoped Cart owner identity',
);
forbidText(journal, 'rustok_cart::entities::', 'checkout journal cannot query Cart persistence');
forbidText(journal, 'in_process_cart_checkout_identity_read_port', 'checkout journal must never instantiate a local Cart owner');
requireText(journal, 'cart_identity_reads: None,', 'new journal has no implicit Cart reader');
requireText(journal, '.ok_or(CheckoutOperationError::CartOwnerRead { retryable: true })?', 'fresh admission refuses absent Cart reader');
requireText(journal, 'cart.tenant_id == tenant_id && cart.cart_id == cart_id', 'exact owner identity proof');
requireText(journal, '"cart.checkout_identity_timeout"', 'bounded Cart identity lookup');

forbidText(journal, '.read_cart_checkout_snapshot(', 'checkout admission cannot require a buyer projection');
requireText(
  read('crates/modules/rustok-payment/ports/src/checkout_admission.rs'),
  'Self::Open => CHECKOUT_OPERATION_ADMISSION_OPEN,',
  'open level from the event vocabulary',
);
requireText(
  read('crates/modules/rustok-payment/ports/src/checkout_admission.rs'),
  'Self::Settling => CHECKOUT_OPERATION_ADMISSION_SETTLING,',
  'settling level from the event vocabulary',
);
requireText(
  read('crates/modules/rustok-payment/ports/src/checkout_admission.rs'),
  'Self::Closed => CHECKOUT_OPERATION_ADMISSION_CLOSED,',
  'closed level from the event vocabulary',
);
requireText(journal, 'const fn checkout_execution_admission_for_status(', 'status to level derivation');
requireText(journal, '| CheckoutOperationStatus::RetryableError => ProviderExecutionAdmission::Open,', 'open status set');
requireText(
  journal,
  '| CheckoutOperationStatus::ReconciliationRequired => ProviderExecutionAdmission::Settling,',
  'settling status set',
);
requireText(journal, '| CheckoutOperationStatus::Failed => ProviderExecutionAdmission::Closed,', 'closed status set');
requireText(journal, 'fn unchanged(level: ProviderExecutionAdmission) -> Self {', 'lease writes');
requireText(journal, 'fn epoch_delta(self) -> i64 {', 'epoch delta');
requireText(
  journal,
  'Expr::col(checkout_operation::Column::AdmissionEpoch),',
  'in-statement epoch bump',
);

// Every status write also writes the admission level and its generation, so the
// level can never drift away from the status the row carries.
const admissionWriters = countText(journal, 'checkout_operation::Column::ExecutionAdmission,');
const epochWriters = countText(journal, 'checkout_operation::Column::AdmissionEpoch,');
if (admissionWriters !== 7 || epochWriters !== 7) {
  failures.push(
    `expected 7 status writers to carry the admission columns, found ${admissionWriters} and ${epochWriters}`,
  );
}
const statusWriters = [
  'pub async fn claim_execution(',
  'pub async fn claim_compensation(',
  'pub async fn park_exhausted_compensation(',
  'pub async fn request_compensation_retry(',
  'pub async fn resolve_reconciliation_required(',
  'async fn release_lease_with_error(',
  'async fn mark_terminal_in_tx(',
];
for (const writer of statusWriters) {
  const start = journal.indexOf(writer);
  if (start < 0) {
    failures.push(`status writer ${writer} not found`);
    continue;
  }
  const body = journal.slice(start, start + 9000);
  if (!body.includes('checkout_operation::Column::ExecutionAdmission,')) {
    failures.push(`${writer} writes a status without the admission level`);
  }
  if (!body.includes('checkout_operation::Column::AdmissionEpoch,')) {
    failures.push(`${writer} writes a status without the admission generation`);
  }
}

// The level vocabulary is owned by the event contract, not re-declared here.
for (const literal of ['"open"', '"settling"', '"closed"']) {
  forbidText(journal, `= ${literal};`, `duplicated admission vocabulary ${literal}`);
}

// --- admission event (rustok-events) --------------------------------------
const events = read('crates/libs/rustok-events/src/checkout_operation.rs');
requireText(
  events,
  'CHECKOUT_OPERATION_ADMISSION_CHANGED_EVENT_TYPE: &str =\n    "checkout.operation.admission_changed";',
  'admission changed event type',
);
requireText(events, 'pub const CHECKOUT_OPERATION_ADMISSIONS: &[&str]', 'bounded levels');
requireText(events, 'AdmissionChanged {', 'admission changed variant');
requireText(events, 'previous_admission: Option<String>,', 'previous level payload');
requireText(events, 'admission_epoch: i64,', 'generation payload');
requireText(
  events,
  'Self::AdmissionChanged { .. } => CHECKOUT_OPERATION_ADMISSION_CHANGED_EVENT_TYPE,',
  'admission changed event routing',
);
requireText(
  events,
  'validators::validate_range("admission_epoch", *admission_epoch, 1, i64::MAX)?;',
  'positive generation validation',
);
requireText(
  events,
  'validate_bounded_label("admission", admission, CHECKOUT_OPERATION_ADMISSIONS)?;',
  'bounded level validation',
);

const eventsLib = read('crates/libs/rustok-events/src/lib.rs');
requireText(eventsLib, 'CHECKOUT_OPERATION_ADMISSIONS', 'admission vocabulary re-export');
requireText(
  eventsLib,
  'CHECKOUT_OPERATION_ADMISSION_CHANGED_EVENT_TYPE',
  'admission changed event type re-export',
);

// --- in-transaction publication -------------------------------------------
requireText(
  journal,
  'self.event_bus\n            .publish_contract_in_tx(\n                txn,\n                operation.tenant_id,\n                None,\n                CheckoutOperationEvent::AdmissionChanged {',
  'admission event written inside the writer transaction',
);

const journalCode = maskRustNonCode(journal);
const writerBody = (signature) => {
  const start = journalCode.indexOf(signature);
  if (start < 0) return '';
  const after = journalCode.slice(start + signature.length);
  const end = after.search(/^    (?:pub(?:\(crate\))? )?(?:async )?fn /m);
  return end < 0 ? after : after.slice(0, end);
};
const writers = [
  'pub async fn begin(',
  'async fn release_lease_with_error(',
  'pub async fn resolve_reconciliation_required(',
];
for (const writer of writers) {
  const body = writerBody(writer);
  if (!body) {
    failures.push(`writer ${writer} not found`);
    continue;
  }
  const publish = body.indexOf('self.publish_admission_changed(');
  const commit = body.indexOf('txn.commit().await?');
  if (publish < 0) {
    failures.push(`${writer} must publish the admission change`);
  } else if (commit >= 0 && publish > commit) {
    failures.push(`${writer} publishes the admission change after the commit`);
  }
}

// Terminal writes are shared by the standalone wrapper and compensation's
// caller-owned transaction. Follow the actual transaction across that seam.
const terminal = writerBody('async fn mark_terminal(');
const terminalWrite = terminal.search(/\.mark_terminal_in_tx\(&txn, tenant_id, id, transition\)\s*\.await\?/);
const terminalCommit = terminal.indexOf('txn.commit().await?');
if (terminalWrite < 0 || terminalCommit <= terminalWrite) {
  failures.push('mark_terminal must await the terminal write in its own transaction before committing');
}

const terminalInTx = writerBody('async fn mark_terminal_in_tx(');
const terminalUpdate = terminalInTx.indexOf('update.exec(txn).await?');
const terminalPublish = terminalInTx.search(
  /if admission\.changes_the_level\(\)\s*\{\s*self\.publish_admission_changed\(txn, &operation, Some\(admission\.previous\)\)\s*\.await\?/,
);
if (terminalUpdate < 0 || terminalPublish <= terminalUpdate || terminalInTx.includes('txn.commit(')) {
  failures.push('mark_terminal_in_tx must update and publish on the borrowed transaction without committing it');
}
const compensatedInTx = writerBody('pub(crate) async fn mark_compensated_in_tx(');
if (!/self\.mark_terminal_in_tx\(\s*txn,\s*tenant_id,\s*id,/.test(compensatedInTx)) {
  failures.push('mark_compensated_in_tx must forward the caller transaction');
}

// --- payment half: the claim gate that replaced the trigger ------------------
const paymentMigration = read(
  'crates/modules/rustok-payment/src/migrations/m20261007_000122_add_provider_operation_admission.rs',
);
requireText(
  paymentMigration,
  'ck_payment_provider_operations_admission_epoch',
  'payment admission epoch constraint',
);
requireText(
  paymentMigration,
  'ck_payment_provider_operations_admission_refusal',
  'payment refusal code constraint',
);
requireText(
  paymentMigration,
  'admission_refusal_code IN (',
  'bounded refusal vocabulary constraint',
);
for (const code of [
  'checkout_admission_settling',
  'checkout_admission_closed',
  'checkout_admission_unavailable',
  'checkout_admission_epoch_mismatch',
  'checkout_admission_effect_unknown',
]) {
  requireText(paymentMigration, `'${code}'`, `bounded refusal vocabulary ${code}`);
}
for (const join of ['from checkout_operations', 'join checkout_operations']) {
  forbidText(paymentMigration, join, `payment migration reading the checkout table (${join})`);
}
const paymentMigrationsMod = read('crates/modules/rustok-payment/src/migrations/mod.rs');
requireText(
  paymentMigrationsMod,
  'mod m20261007_000122_add_provider_operation_admission;',
  'payment admission migration module',
);
requireText(
  paymentMigrationsMod,
  'm20261007_000122_add_provider_operation_admission::Migration),',
  'payment admission migration registration',
);

const paymentEntity = read('crates/modules/rustok-payment/src/entities/provider_operation.rs');
requireText(paymentEntity, 'pub admission_epoch: i64,', 'provider operation generation column');
requireText(
  paymentEntity,
  'pub admission_refusal_code: Option<String>,',
  'provider operation refusal diagnosis column',
);
requireText(
  paymentEntity,
  'pub admission_refused_at: Option<DateTimeWithTimeZone>,',
  'provider operation refusal timestamp column',
);

const paymentAdmission = read(
  'crates/modules/rustok-payment/ports/src/checkout_admission.rs',
);
requireText(
  paymentAdmission,
  'pub trait CheckoutExecutionAdmissionPort: Send + Sync {',
  'checkout admission owner port',
);
requireText(
  paymentAdmission,
  'async fn read_checkout_execution_admission(',
  'checkout admission read',
);
requireText(paymentAdmission, 'pub enum ProviderExecutionAdmission {', 'payment level vocabulary');
requireText(
  paymentAdmission,
  'Self::Open => CHECKOUT_OPERATION_ADMISSION_OPEN,',
  'payment level labels from the event contract',
);
requireText(
  paymentAdmission,
  'pub fn decide_checkout_admission_claim(',
  'single claim decision implementation',
);
requireText(
  paymentAdmission,
  'Some(ProviderExecutionEffect::Unwinding) => CheckoutAdmissionDecision::Unfenced,',
  'unwinding effects stay admitted',
);
requireText(
  paymentAdmission,
  'pub fn checkout_operation_id_from_metadata(metadata: &serde_json::Value) -> Option<Uuid> {',
  'checkout link read from the payment-owned collection metadata',
);
for (const label of [
  'checkout_admission_settling',
  'checkout_admission_closed',
  'checkout_admission_unavailable',
  'checkout_admission_epoch_mismatch',
  'checkout_admission_effect_unknown',
]) {
  requireText(paymentAdmission, `=> "${label}",`, `bounded refusal code ${label}`);
}

const paymentJournal = read('crates/modules/rustok-payment/src/services/provider_operation.rs');
const paymentFence = read('crates/modules/rustok-payment/src/checkout_admission_fence.rs');
requireText(
  paymentJournal,
  'pub fn with_checkout_execution_admission_port(',
  'claim gate admission port wiring',
);
requireText(paymentJournal, 'pub async fn claim_execution(', 'claim gate entry point');
requireText(
  paymentFence,
  'async fn stamp_admission(',
  'park-time generation stamp owner command',
);
requireText(
  paymentFence,
  'payment_collection::Column::CartId.eq(request.cart_id)',
  'cart-scoped stamp resolves the cart\'s collections',
);
requireText(
  paymentFence,
  'provider_operation::Column::PaymentCollectionId.is_in(collection_ids)',
  'cart-scoped stamp bounds the operation set by the resolved collections',
);
requireText(
  paymentJournal,
  'provider_operation::Column::AdmissionEpoch.is_in([0, epoch])',
  'unobserved generation adoption is bounded to the open level',
);
requireText(
  paymentJournal,
  'provider_operation::Column::AdmissionEpoch.eq(epoch)',
  'single conditional claim write on the generation',
);
requireText(
  paymentJournal,
  'async fn record_admission_refusal(',
  'refusal recording',
);
requireText(
  paymentJournal,
  'record_provider_execution_admission_refused(',
  'refusal metric',
);
requireText(
  paymentJournal,
  'refusal_metric_operation_label(operation),',
  'bounded refusal metric operation label',
);
requireText(
  paymentAdmission,
  'pub fn refusal_metric_operation_label(',
  'bounded refusal metric label owner',
);
for (const label of ['"extending"', '"unwinding"', '"unknown"']) {
  requireText(
    paymentAdmission,
    label,
    `bounded refusal metric label ${label}`,
  );
}
requireText(
  paymentJournal,
  'pub fn execution_admission_refusal_error(',
  'bounded refusal error for claim callers',
);
forbidText(paymentJournal, 'checkout_operations', 'payment reading the checkout table');
forbidText(
  paymentJournal,
  'CREATE TRIGGER',
  'claim gate implemented as a database trigger',
);

const checkoutAdmissionPort = read(
  'crates/modules/rustok-commerce/src/services/checkout_execution_admission.rs',
);
requireText(
  checkoutAdmissionPort,
  'impl CheckoutExecutionAdmissionPort for CheckoutExecutionAdmissionReader {',
  'commerce admission port implementation',
);
requireText(
  checkoutAdmissionPort,
  'checkout_operation::Column::TenantId.eq(tenant_id)',
  'tenant-scoped admission read',
);
requireText(
  checkoutAdmissionPort,
  'pub fn checkout_execution_admission_port(',
  'commerce admission port factory',
);

const stages = read('crates/modules/rustok-commerce/src/services/checkout_payment_stages.rs');
requireText(stages, 'payment_port: Arc<dyn CheckoutPaymentExecutionPort>', 'selected Payment execution capability');
forbidText(stages, 'InProcessCheckoutPaymentExecutionPort', 'native factory inside Commerce stage');
forbidText(stages, 'in_process_checkout_payment_execution_port(', 'native factory inside Commerce stage');
const paymentAdminCollection = read('crates/modules/rustok-payment/src/admin_collection_command.rs');
requireText(paymentAdminCollection, 'with_checkout_execution_admission_port(', 'selected admin collection writer must receive checkout admission');
const paymentCheckoutOwner = read('crates/modules/rustok-payment/src/checkout_execution/prepare_authorize.rs');
requireText(paymentCheckoutOwner, 'with_checkout_execution_admission_port(', 'selected checkout execution writer must receive checkout admission');

// Compensation is an owner-local unwinding effect, not extension of checkout:
const mountedCompensation = read('crates/modules/rustok-commerce/src/services/checkout_compensation_owner_ports.rs');
requireText(mountedCompensation, '.compensate_checkout_payment(', 'selected payment compensation command');
forbidText(mountedCompensation, 'PaymentProviderOperationJournal', 'Commerce must not reconstruct payment admission or journal');
const paymentCompensation = read('crates/modules/rustok-payment/src/checkout_compensation.rs');
requireText(paymentCompensation, 'Cancellation claims are unwinding effects', 'owner compensation admission policy');
requireText(paymentCompensation, 'operation_journal: PaymentProviderOperationJournal::new(db)', 'owner journal without extending-effect admission');
requireText(paymentCompensation, 'reject_unsafe_provider_operations(', 'unresolved provider-effect refusal');
requireText(paymentCompensation, '.cancel_collection(', 'owner cancellation effect');
const serverRuntime = read('apps/server/src/services/commerce_provider_runtime.rs');
requireText(serverRuntime, 'InProcessCheckoutPaymentExecutionPort::with_provider_registry(', 'native execution only in host');
const executionStart = serverRuntime.indexOf('InProcessCheckoutPaymentExecutionPort::with_provider_registry(');
const execution = serverRuntime.slice(executionStart, executionStart + 600);
requireText(execution, 'checkout_admission.clone()', 'selected checkout admission wired to native execution');
requireText(serverRuntime, 'selected_checkout_admission.unwrap_or_else', 'withdrawn admission is unavailable not a local fallback');
requireText(serverRuntime, 'UnavailableCheckoutExecutionAdmissionPort', 'unwinding effects remain available while admission is withheld');

requireText(
  serverRuntime,
  'rustok_commerce::checkout_execution_admission_port(',
  'host runtime admin collection command admission wiring',
);
const commerceLib = read('crates/modules/rustok-commerce/src/lib.rs');
for (const retired of ['payment_orchestration.rs', 'journaled_payment_provider.rs']) {
  if (existsSync(new URL('crates/modules/rustok-commerce/src/services/' + retired, root))) {
    failures.push(`retired parallel Payment authority exists: ${retired}`);
  }
}
forbidText(commerceLib, 'PaymentOrchestrationService', 'retired parallel Payment authority export');

requireText(
  commerceLib,
  'pub use services::checkout_execution_admission_port;',
  'commerce admission port factory export',
);
const controllers = read('crates/modules/rustok-commerce/src/controllers/mod.rs');
requireText(
  controllers,
  'checkout_execution_admission_port(db.clone()),',
  'admin collection command runtime admission wiring',
);
requireText(controllers, 'selected_payment_admin_collection_command_from_host(runtime)', 'selected admin command runtime');
const graphqlPaymentCommands = read(
  'crates/modules/rustok-commerce/src/graphql_runtime/payment_commands.rs',
);
requireText(graphqlPaymentCommands, 'selected_payment_command_runtime_from_host(inputs.host())', 'GraphQL selected owner command');
if (graphqlPaymentCommands.includes('::in_process(')) failures.push('GraphQL cannot create a native Payment runtime');

// The park stamps the new generation before the new level becomes visible, so a
// claim decided under the previous generation fails its own conditional write.
requireText(
  journal,
  'async fn invalidate_provider_execution_admitted_by(',
  'park-time claim invalidation',
);
requireText(
  journal,
  '.stamp_admission(txn, context, request)',
  'park-time generation stamp call',
);
requireText(
  journal,
  'cart_id: operation.cart_id,',
  'the fence passes the cart, not the payment collection binding',
);
forbidText(
  journal,
  'PaymentProviderOperationJournal::new(',
  'the fence must not read the payment collection binding',
);
requireText(
  journal,
  'self.invalidate_provider_execution_admitted_by(txn, operation)',
  'invalidation inside the admission publication',
);
requireText(journal, 'validate_stamped_checkout_payment_admission(', 'selected fence must prove exact scope before publishing');
requireText(paymentFence, 'transaction: &DatabaseTransaction', 'Payment borrows the writer transaction');
requireText(paymentJournal, 'validate_checkout_execution_admission_record(', 'claim gate verifies reply scope');
requireText(serverRuntime, 'in_process_checkout_payment_admission_fence_port()', 'host selects native fence');
forbidText(journal, 'in_process_checkout_payment_admission_fence_port(', 'Commerce journal cannot manufacture native fence');


// --- trigger cutover -------------------------------------------------------
const triggerDrop = read(
  'crates/modules/rustok-commerce/src/migrations/m20261007_000013_drop_provider_execution_checkout_guard.rs',
);
requireText(
  triggerDrop,
  'DROP TRIGGER IF EXISTS payment_provider_operations_checkout_guard',
  'provider execution guard removal',
);
requireText(
  triggerDrop,
  'DROP FUNCTION IF EXISTS block_provider_execution_during_checkout_compensation();',
  'provider execution guard function removal',
);
requireText(
  triggerDrop,
  'CREATE TRIGGER payment_provider_operations_checkout_guard',
  'guard restoration in down()',
);

// The payment-collection binding guard is dropped the same way: the binding
// write moves to `checkpoint` and the race it closed is fenced on the cart.
const bindingTriggerDrop = read(
  'crates/modules/rustok-commerce/src/migrations/m20261007_000015_drop_payment_collection_binding_trigger.rs',
);
requireText(
  bindingTriggerDrop,
  'DROP TRIGGER IF EXISTS payment_collections_bind_checkout_operation',
  'binding trigger removal (postgres)',
);
requireText(
  bindingTriggerDrop,
  'DROP FUNCTION IF EXISTS bind_checkout_payment_collection();',
  'binding trigger function removal (postgres)',
);
requireText(
  bindingTriggerDrop,
  'DROP TRIGGER IF EXISTS payment_collections_bind_checkout_operation_insert;',
  'binding trigger removal (sqlite/mysql insert)',
);
requireText(
  bindingTriggerDrop,
  'DROP TRIGGER IF EXISTS payment_collections_bind_checkout_operation_update;',
  'binding trigger removal (sqlite/mysql update)',
);
requireText(
  bindingTriggerDrop,
  'CREATE OR REPLACE FUNCTION bind_checkout_payment_collection()',
  'binding trigger restoration in down()',
);
requireText(
  bindingTriggerDrop,
  'CREATE TRIGGER payment_collections_bind_checkout_operation',
  'binding trigger restoration in down() (postgres)',
);
requireText(
  bindingTriggerDrop,
  'CREATE TRIGGER payment_collections_bind_checkout_operation_insert',
  'binding trigger restoration in down() (sqlite/mysql)',
);
requireText(
  journal,
  'The scope is the cart, not `operation.payment_collection_id`',
  'the invalidation documents why it does not read the binding',
);

// The binding the guard used to write is now write-once in typed Rust: the
// checkpoint accepts an unbound operation, re-asserts the collection it already
// carries and refuses to re-point the operation at another one in the same
// conditional write.
requireText(
  journal,
  '.filter(binding.is_null())',
  'selected authorization proof fills only an empty binding',
);
requireText(
  journal,
  '.filter(binding.eq(payment_collection_id))',
  'checkpoint re-asserts the collection it already carries',
);
requireText(
  journal,
  'is already bound to payment collection',
  'checkpoint refuses to re-point the binding',
);
requireText(
  journal,
  'The binding is write-once',
  'the checkpoint documents the write-once binding',
);
requireText(journal, 'first Payment collection binding requires selected authorization proof', 'bare collection UUID cannot grant first binding');
requireText(journal, 'validate_checkout_payment_response(', 'first binding verifies the portable selected Payment receipt');
requireText(journal, '.find_bound(', 'first binding checks immutable order plan');
requireText(journal, '.filter(checkout_operation::Column::OrderId.eq(identity.order_id))', 'first binding fences Order identity');
requireText(journal, '.filter(checkout_operation::Column::SnapshotHash.eq(current.snapshot_hash))', 'first binding fences the immutable snapshot');
forbidText(journal, 'rustok_payment::', 'checkout journal cannot import the native Payment engine');
const paymentStages = read('crates/modules/rustok-commerce/src/services/checkout_payment_stages.rs');
requireText(paymentStages, '.checkpoint_payment_authorized(', 'selected authorization response is used at first binding');
requireText(paymentStages, 'payment_response_unverified()', 'unverified authorization is routed to reconciliation');

const commerceMigrationsMod = read('crates/modules/rustok-commerce/src/migrations/mod.rs');
requireText(
  commerceMigrationsMod,
  'm20261007_000013_drop_provider_execution_checkout_guard::Migration,',
  'trigger drop migration registration',
);
requireText(
  commerceMigrationsMod,
  '"m20261007_000013_drop_provider_execution_checkout_guard",',
  'trigger drop migration dependency',
);

// --- refusal metric --------------------------------------------------------
const telemetry = read('crates/libs/rustok-telemetry/src/metrics.rs');
requireText(
  telemetry,
  '"rustok_payment_provider_execution_admission_refused_total"',
  'refusal metric name',
);
requireText(
  telemetry,
  '&["operation", "reason"],',
  'bounded refusal metric labels',
);
requireText(
  telemetry,
  'registry.register(Box::new(PROVIDER_EXECUTION_ADMISSION_REFUSED_TOTAL.clone()))?;',
  'refusal metric registration',
);
requireText(
  telemetry,
  'pub fn record_provider_execution_admission_refused(',
  'refusal metric recorder',
);

if (failures.length > 0) {
  console.error('checkout execution admission contract verification failed:');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log('checkout execution admission contract verification passed');
