#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');

const source = read('crates/modules/rustok-commerce/src/controllers/reconciliation.rs');
const labelRecovery = read(
  'crates/modules/rustok-fulfillment/src/admin_create_command.rs',
);
const localRecovery = read(
  'crates/modules/rustok-fulfillment/src/admin_command/recovery.rs',
);

const openapi = read('crates/modules/rustok-commerce/src/openapi.rs');
const failures = [];

const requireText = (content, value, label) => {
  if (!content.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (content, value, label) => {
  if (content.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const matchArmBody = (content, arm, label) => {
  const start = content.indexOf(arm);
  if (start < 0) {
    failures.push(`${label}: unable to find match arm ${arm}`);
    return '';
  }
  let depth = 0;
  for (let index = content.indexOf('{', start); index < content.length; index += 1) {
    if (content[index] === '{') depth += 1;
    else if (content[index] === '}') {
      depth -= 1;
      if (depth === 0) return content.slice(start, index + 1);
    }
  }
  failures.push(`${label}: unterminated match arm ${arm}`);
  return '';
};
const between = (content, start, end, label) => {
  const startIndex = content.indexOf(start);
  const endIndex = content.indexOf(end, startIndex + start.length);
  if (startIndex < 0 || endIndex < 0) {
    failures.push(`${label}: unable to isolate source block`);
    return '';
  }
  return content.slice(startIndex, endIndex);
};
const requireBefore = (content, first, second, label) => {
  const firstIndex = content.indexOf(first);
  const secondIndex = content.indexOf(second);
  if (firstIndex < 0 || secondIndex < 0 || firstIndex > secondIndex) {
    failures.push(`${label}: ${first} must precede ${second}`);
  }
};



for (const [value, label] of [
  ['ship_fulfillment_with_provider_result(', 'local ship reconciliation must retain provider receipt'],
  ['reship_fulfillment_with_prepared_provider_result(', 'local reship reconciliation must retain provider receipt'],
  ['cancel_fulfillment_with_provider_result(', 'local cancel reconciliation must retain provider receipt'],
  ['context.with_idempotency_key(operation.idempotency_key.clone())', 'local reconciliation request identity'],
]) requireText(localRecovery, value, label);

for (const forbidden of [
  '.ship_fulfillment(tenant_id, operation.fulfillment_id, input)',
  '.reship_fulfillment(tenant_id, operation.fulfillment_id, input)',
  '.cancel_fulfillment(tenant_id, operation.fulfillment_id, input)',
]) forbidText(localRecovery, forbidden, 'local reconciliation must not strip the provider receipt');

for (const [value, label] of [
  ['mark_reconciliation_required(', 'create-label recovery reconciliation checkpoint'],
  ['mark_execution_reconciliation_required(', 'create-label recovery execution quarantine'],
  ['request.idempotency_key.as_deref().map(str::trim)', 'create-label recovery request idempotency binding'],
  ['"fulfillment.reconciliation_required"', 'create-label recovery reconciliation classification'],
  ['commit_create_label_provider_result(', 'create-label recovery owner persistence boundary'],
]) requireText(labelRecovery, value, label);

forbidText(
  labelRecovery,
  '.mark_committed(tenant_id, operation_id)',
  'create-label recovery journal-only commit',
);
// The arm is pinned by its body, not by a copied indentation: brace matching keeps the
// check valid when the arm is reformatted, which the previous multi-line literal was not
// (it was a syntax error, so this guard never ran at all).
const createLabelArm = matchArmBody(
  localRecovery,
  '"create_label" => {',
  'create-label local reconciliation arm',
);
forbidText(
  createLabelArm,
  'journal.mark_committed',
  'create-label local reconciliation journal-only commit',
);
requireText(
  labelRecovery,
  'commit_create_label_provider_result(',
  'create-label recovery owner persistence boundary',
);
requireText(
  localRecovery,
  'commit_create_label_provider_result(',
  'create-label local reconciliation owner persistence boundary',
);
forbidText(
  labelRecovery,
  'let _ = journal',
  'create-label recovery silent reconciliation checkpoint suppression',
);

const retryLabel = between(
  labelRecovery,
  'const OPERATION: &str = "retry_create_label";',
  '    async fn saved_create_label_request(',
  'native label retry',
);
const savedLabelInput = between(
  labelRecovery,
  '    async fn saved_create_label_request(',
  '    async fn execute_create_label(',
  'native carrier input recovery',
);
const executeLabel = between(
  labelRecovery,
  '    async fn execute_create_label(',
  '    async fn commit_create_label_provider_result(',
  'native carrier execution',
);
requireText(savedLabelInput, 'serde_json::from_value(operation.request_payload.clone())', 'decode original carrier input');
requireBefore(retryLabel, '.saved_create_label_request(', '.execute_create_label(', 'validate original request before claiming execution');
requireBefore(executeLabel, '.claim_execution(', '.execute_create_label(provider_id, request)', 'claim operation before invoking carrier');

for (const [value, label] of [
  ['Json<Vec<provider_operation::Model>>', 'raw provider-operation list response'],
  ['HttpResult<Json<Vec<provider_operation::Model>>>', 'raw provider-operation list result type'],
  ['HttpResult<Json<provider_operation::Model>>', 'raw provider-operation result type'],
  ['Ok(Json(operations))', 'raw provider-operation list serialization'],
  ['Ok(Json(operation))', 'raw provider-operation serialization'],
]) forbidText(source, value, label);

for (const [value, label] of [
  ['struct AdminReconciliationProviderOperationResponse {', 'safe provider-operation response projection'],
  ['provider_result_present: bool,', 'provider result presence projection'],
  ['error_present: bool,', 'error presence projection'],
]) requireText(source, value, label);

const reconciliationRead = read('crates/modules/rustok-fulfillment/src/fulfillment_read.rs');
requireText(reconciliationRead, 'operation.provider_result.is_some()', 'owner result presence projection');
requireText(reconciliationRead, 'operation.error_message.is_some()', 'owner error presence projection');
const listRoute = between(source, 'pub async fn list_reconciliation_required(', '#[utoipa::path(');
requireText(listRoute, '.list_reconciliation_operations(', 'list uses selected owner read');
forbidText(listRoute, 'FulfillmentProviderOperationRecovery::new', 'list cannot construct embedded journal recovery');

const quarantineRoute = between(source, 'pub async fn quarantine_stale_executing(', 'pub async fn resolve_unknown_as_failed(');
requireText(quarantineRoute, '.quarantine_stale_provider_operations(', 'quarantine uses selected owner command');
forbidText(source, 'FulfillmentProviderOperationRecovery::new', 'mounted reconciliation cannot use an embedded recovery journal');

const resolveRoutes = between(source, 'pub async fn resolve_unknown_as_failed(', 'pub async fn retry_local_persistence(');
requireText(resolveRoutes, '.resolve_provider_operation(', 'confirmation uses selected owner command');
forbidText(resolveRoutes, 'FulfillmentProviderOperationRecovery::new', 'confirmation cannot use an embedded fallback');
const resolutionOwner = read('crates/modules/rustok-fulfillment/src/admin_command.rs');
requireText(resolutionOwner, '.quarantine_stale_executing(tenant_id, cutoff, request.limit)', 'quarantine inside Fulfillment');
requireText(resolutionOwner, 'stale_after_seconds.clamp(60, 7 * 24 * 60 * 60)', 'bounded stale interval inside owner');
requireText(resolutionOwner, '.resolve_unknown_as_succeeded_snapshot(', 'owner checks retained success evidence');
requireText(resolutionOwner, '.resolve_unknown_as_failed_snapshot(', 'owner checks retry safety');
requireText(resolutionOwner, '"fulfillment.reconciliation_encoding_failed"', 'typed encoding failure crosses owner port');

const ownerMapper = between(
  source,
  'fn map_reconciliation_fulfillment_error(',
  'fn map_reconciliation_orchestration_error(',
  'reconciliation fulfillment mapper',
);
const orchestrationMapper = between(
  source,
  'fn map_reconciliation_orchestration_error(',
  'fn map_provider_result_encoding_error(',
  'reconciliation orchestration mapper',
);
const encodingMapper = between(
  source,
  'fn map_provider_result_encoding_error(',
  'fn require_manage_permission(',
  'provider result encoding mapper',
);

for (const [value, label] of [
  ['struct AdminReconciliationErrorContext {', 'typed route context'],
  ['tenant_id: Uuid,', 'typed tenant identity'],
  ['actor_id: Uuid,', 'typed actor identity'],
  ['provider_operation_id: Option<Uuid>,', 'typed optional operation identity'],
  ["operation: &'static str,", 'static route operation'],
  ['struct AdminReconciliationDiagnosticContext {', 'diagnostic context'],
  ['tenant_id: uuid_shape(context.tenant_id)', 'tenant shape projection'],
  ['actor_id: uuid_shape(context.actor_id)', 'actor shape projection'],
  [
    'provider_operation_id: optional_uuid_shape(context.provider_operation_id)',
    'operation shape projection',
  ],
  ['struct AdminReconciliationDiagnosticError;', 'redacted diagnostic error'],
  ['formatter.write_str("redacted")', 'redacted debug output'],
  ["fn uuid_shape(value: Uuid) -> &'static str", 'required UUID shape helper'],
  ["fn optional_uuid_shape(value: Option<Uuid>) -> &'static str", 'optional UUID shape helper'],
  ['"nil"', 'nil shape'],
  ['"non_nil"', 'non-nil shape'],
  ['"absent"', 'absent optional shape'],
  ['"present_nil"', 'present nil optional shape'],
  ['"present_non_nil"', 'present non-nil optional shape'],
  ['[Permission::FULFILLMENTS_MANAGE]', 'manage permission'],
]) requireText(source, value, label);

for (const [value, label] of [
  ['"list_reconciliation_required"', 'list operation context'],
  ['"quarantine_stale_executing"', 'quarantine operation context'],
  ['"resolve_unknown_as_failed"', 'resolve-failed operation context'],
  ['"resolve_unknown_as_succeeded"', 'resolve-succeeded operation context'],
  ['"retry_local_persistence"', 'retry-local operation context'],
  ['"retry_create_label"', 'retry-label operation context'],
  ['auth.user_id', 'truthful actor identity'],
  ['Some(operation_id)', 'truthful provider operation identity'],
  ['map_reconciliation_fulfillment_error(', 'owner mapper handoff'],
  ['map_reconciliation_orchestration_error(', 'orchestration mapper handoff'],
  ['map_provider_result_encoding_error(context)', 'encoding mapper handoff'],
]) requireText(source, value, label);

for (const [value, label] of [
  ['FulfillmentError::Validation(_)', 'validation variant'],
  ['FulfillmentError::ShippingOptionNotFound(_)', 'shipping-option not-found variant'],
  ['FulfillmentError::FulfillmentNotFound(_)', 'fulfillment not-found variant'],
  ['FulfillmentError::InvalidTransition { .. }', 'transition variant'],
  ['FulfillmentError::Database(_)', 'database variant'],
  [
    'let context = AdminReconciliationDiagnosticContext::from(&context);',
    'owner diagnostic projection',
  ],
  ['let error = AdminReconciliationDiagnosticError;', 'owner error shadow'],
  ['error = ?error', 'redacted owner error event'],
  ['tenant_id = %context.tenant_id', 'bounded tenant log'],
  ['actor_id = %context.actor_id', 'bounded actor log'],
  [
    'provider_operation_id = %context.provider_operation_id',
    'bounded optional operation log',
  ],
  ['operation = %context.operation', 'bounded route operation log'],
  ['owner = ADMIN_RECONCILIATION_FULFILLMENT_OWNER', 'owner log'],
  ['boundary = ADMIN_RECONCILIATION_BOUNDARY', 'boundary log'],
  ['"Fulfillment request is invalid"', 'static validation envelope'],
  ['"Commerce resource not found"', 'static not-found envelope'],
  [
    '"Fulfillment operation conflicts with the current state"',
    'static conflict envelope',
  ],
  ['"Fulfillment storage is temporarily unavailable"', 'static storage envelope'],
  ['HttpError::new(status, code, message)', 'single owner envelope constructor'],
]) requireText(ownerMapper, value, label);
requireBefore(
  ownerMapper,
  'FulfillmentError::Validation(_)',
  'let context = AdminReconciliationDiagnosticContext::from(&context);',
  'owner typed policy before projection',
);
requireBefore(
  ownerMapper,
  'let error = AdminReconciliationDiagnosticError;',
  'tracing::error!(',
  'owner error shadow before event',
);

for (const [value, label] of [
  ['FulfillmentOrchestrationError::Fulfillment(error)', 'nested owner delegation'],
  ['FulfillmentOrchestrationError::OrderNotFound(_)', 'order-not-found variant'],
  ['FulfillmentOrchestrationError::Database(_)', 'database variant'],
  ['FulfillmentOrchestrationError::Validation(_)', 'validation variant'],
  [
    'FulfillmentOrchestrationError::ProviderAfterPersistence { .. }',
    'provider-after-persistence variant',
  ],
  [
    'FulfillmentOrchestrationError::PersistenceAfterProvider { .. }',
    'persistence-after-provider variant',
  ],
  [
    'let context = AdminReconciliationDiagnosticContext::from(&context);',
    'orchestration diagnostic projection',
  ],
  ['let error = AdminReconciliationDiagnosticError;', 'orchestration error shadow'],
  ['owner = ADMIN_RECONCILIATION_ORCHESTRATION_OWNER', 'orchestration owner log'],
  ['tenant_id = %context.tenant_id', 'bounded orchestration tenant log'],
  ['actor_id = %context.actor_id', 'bounded orchestration actor log'],
  [
    'provider_operation_id = %context.provider_operation_id',
    'bounded orchestration operation identity log',
  ],
  ['"Fulfillment operation requires reconciliation"', 'static reconciliation envelope'],
  ['HttpError::new(status, code, message)', 'single orchestration envelope constructor'],
]) requireText(orchestrationMapper, value, label);
requireBefore(
  orchestrationMapper,
  'FulfillmentOrchestrationError::OrderNotFound(_)',
  'let context = AdminReconciliationDiagnosticContext::from(&context);',
  'orchestration typed policy before projection',
);
requireBefore(
  orchestrationMapper,
  'let error = AdminReconciliationDiagnosticError;',
  'tracing::error!(',
  'orchestration error shadow before event',
);

for (const [value, label] of [
  ['axum::http::StatusCode::INTERNAL_SERVER_ERROR', 'fail-closed encoding status'],
  [
    '"commerce_admin_fulfillment_reconciliation_encoding_failed"',
    'stable encoding code',
  ],
  [
    'let context = AdminReconciliationDiagnosticContext::from(&context);',
    'encoding diagnostic projection',
  ],
  ['let error = AdminReconciliationDiagnosticError;', 'encoding error shadow'],
  ['tenant_id = %context.tenant_id', 'bounded encoding tenant log'],
  ['actor_id = %context.actor_id', 'bounded encoding actor log'],
  [
    'provider_operation_id = %context.provider_operation_id',
    'bounded encoding operation identity log',
  ],
  ['operation = %context.operation', 'encoding operation log'],
  ['error_kind = "encoding"', 'encoding kind log'],
  [
    '"Fulfillment reconciliation result could not be processed safely"',
    'static fail-closed encoding envelope',
  ],
]) requireText(encodingMapper, value, label);
requireBefore(
  encodingMapper,
  'let error = AdminReconciliationDiagnosticError;',
  'tracing::error!(',
  'encoding error shadow before event',
);

for (const value of [
  'tenant_id = %tenant_id',
  'actor_id = %actor_id',
  'provider_operation_id = ?provider_operation_id',
  'provider_operation_id = %provider_operation_id',
  'error.to_string()',
  'format!("failed to serialize provider result:',
]) forbidText(source, value, 'unsafe reconciliation diagnostic or public mapping');

// A `bad_request` with a static code and a static message is an input guard, which this
// controller is allowed to have. What must not exist is a response built from a runtime
// error, so the rule is about the argument rather than about the constructor.
const dynamicBadRequest = [
  ...source.matchAll(/HttpError::bad_request\(\s*([^\s)][^,)]*)/g),
].filter((match) => !/^"[^"]*"$/.test(match[1].trim()));
for (const match of dynamicBadRequest) {
  failures.push(
    `unsafe reconciliation public mapping: forbids dynamic HttpError::bad_request argument ${match[1].trim()}`,
  );
}

for (const [value, label] of [
  ['crate::controllers::reconciliation::list_reconciliation_required', 'OpenAPI reconciliation list registration'],
  ['crate::controllers::reconciliation::quarantine_stale_executing', 'OpenAPI quarantine registration'],
  ['crate::controllers::reconciliation::resolve_unknown_as_failed', 'OpenAPI resolve-failed registration'],
  ['crate::controllers::reconciliation::resolve_unknown_as_succeeded', 'OpenAPI resolve-succeeded registration'],
  ['crate::controllers::reconciliation::retry_local_persistence', 'OpenAPI retry-local registration'],
  ['crate::controllers::reconciliation::retry_create_label', 'OpenAPI retry-create-label registration'],
]) {
  if (!openapi.includes(value)) failures.push(`${label}: missing ${value}`);
}

const unauthorizedResponses = source.match(/status = 401/g) ?? [];
if (unauthorizedResponses.length < 6) {
  failures.push(`OpenAPI authentication responses: expected at least 6, found ${unauthorizedResponses.length}`);
}
const forbiddenResponses = source.match(/status = 403/g) ?? [];
if (forbiddenResponses.length < 6) {
  failures.push(`OpenAPI authorization responses: expected at least 6, found ${forbiddenResponses.length}`);
}

for (const [value, expected, label] of [
  ['AdminReconciliationErrorContext::new(', 5, 'five route contexts, including shared resolution'],
  ['map_reconciliation_fulfillment_error(', 2, 'owner mapper definition and nested orchestration handoff'],
  ['map_reconciliation_orchestration_error(', 2, 'orchestration mapper definition and local retry handoff'],
  ['map_provider_result_encoding_error(', 2, 'encoding mapper definition and handoff'],
]) {
  const count = source.split(value).length - 1;
  if (count !== expected) failures.push(`${label}: expected ${expected}, found ${count}`);
}

for (const [value, label] of [
  ['path = "/admin/fulfillment-provider-operations/reconciliation"', 'OpenAPI reconciliation list path'],
  ['path = "/admin/fulfillment-provider-operations/quarantine-stale"', 'OpenAPI quarantine path'],
  ['path = "/admin/fulfillment-provider-operations/{id}/resolve-failed"', 'OpenAPI resolve-failed path'],
  ['path = "/admin/fulfillment-provider-operations/{id}/resolve-succeeded"', 'OpenAPI resolve-succeeded path'],
  ['path = "/admin/fulfillment-provider-operations/{id}/retry-local"', 'OpenAPI retry-local path'],
  ['path = "/admin/fulfillment-provider-operations/{id}/retry-create-label"', 'OpenAPI retry-create-label path'],
  ['status = 401', 'OpenAPI authentication response'],
  ['status = 403', 'OpenAPI authorization response'],
]) requireText(source, value, label);

for (const [value, label] of [
  ['.route("/reconciliation", get(list_reconciliation_required))', 'list route'],
  ['.route("/quarantine-stale", post(quarantine_stale_executing))', 'quarantine route'],
  ['.route("/{id}/resolve-failed", post(resolve_unknown_as_failed))', 'resolve-failed route'],
  ['"/{id}/resolve-succeeded"', 'resolve-succeeded route'],
  ['.route("/{id}/retry-local", post(retry_local_persistence))', 'retry-local route'],
  ['.route("/{id}/retry-create-label", post(retry_create_label))', 'retry-label route'],
  ['FulfillmentReconciliationService::new(runtime.fulfillment_admin_command_port())', 'local reconciliation uses the selected owner command port'],
  ['.fulfillment_admin_create_command_port()', 'label recovery uses selected owner'],
  ['.retry_create_label(context, RetryCreateLabelRequest { operation_id })', 'label retry sends only the saved operation identity'],
  ['input.limit.unwrap_or(100)', 'bounded input limit'],
]) requireText(source, value, label);

if (failures.length > 0) {
  console.error('Commerce admin fulfillment reconciliation diagnostic-safety verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '✔ Commerce admin fulfillment reconciliation retains typed policies and emits bounded diagnostics',
);
