#!/usr/bin/env node
// Commerce admin order-change native transport diagnostic-safety source guard.

import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function readRepo(relativePath) {
  return readFileSync(path.join(repoRoot, relativePath), "utf8");
}

function fail(message) {
  failures.push(message);
}

function assertContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (!found) fail(description);
}

function assertNotContains(text, pattern, description) {
  const found = typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (found) fail(description);
}

function functionBody(text, functionName) {
  const signature = new RegExp(
    `(?:pub(?:\\([^)]*\\))?\\s+)?(?:async\\s+)?fn\\s+${functionName}(?:<[^>]*>)?\\s*\\(`,
  );
  const match = signature.exec(text);
  if (!match) {
    fail(`missing function ${functionName}`);
    return "";
  }

  const openBrace = text.indexOf("{", match.index);
  if (openBrace === -1) {
    fail(`missing body for function ${functionName}`);
    return "";
  }

  let depth = 0;
  for (let index = openBrace; index < text.length; index += 1) {
    if (text[index] === "{") depth += 1;
    if (text[index] === "}") {
      depth -= 1;
      if (depth === 0) return text.slice(openBrace, index + 1);
    }
  }

  fail(`unterminated body for function ${functionName}`);
  return "";
}

const adapterPath =
  "crates/modules/rustok-commerce/admin/src/transport/native_server_adapter_ssr.rs";
const evidencePath =
  "crates/modules/rustok-commerce/contracts/evidence/admin-order-change-native-error-safety-source.json";
const reviewPath =
  "crates/modules/rustok-commerce/contracts/evidence/admin-order-change-native-error-safety-source-review.json";
const docPath =
  "crates/modules/rustok-commerce/docs/admin-order-change-native-error-safety.md";

const adapter = readRepo(adapterPath);
const evidence = JSON.parse(readRepo(evidencePath));
const review = JSON.parse(readRepo(reviewPath));
const doc = readRepo(docPath);

for (const endpoint of [
  'endpoint = "commerce/admin/order-changes"',
  'endpoint = "commerce/admin/apply-order-change"',
  'endpoint = "commerce/admin/cancel-order-change"',
]) {
  assertContains(adapter, endpoint, `${adapterPath}: missing mounted endpoint ${endpoint}`);
}

for (const marker of [
  "const COMMERCE_ADMIN_ORDER_CHANGE_CONSUMER",
  "const COMMERCE_ADMIN_ORDER_CHANGE_BOUNDARY",
  "fn order_change_correlation_id(",
  "uuid::Uuid::new_v4()",
  "struct OrderChangeRequestContextFacts",
  "fn order_change_request_context_facts(",
  "fn order_change_port_error(",
  "fn order_change_port_context(",
  "fn order_change_context_error<E>(",
  "fn order_change_auth_context_error<E>(",
  "fn order_change_tenant_context_error<E>(",
  "optional_order_change_request_context",
  "struct OrderChangeOwnerErrorContext",
  "fn order_change_owner_error(",
  "error: PortError",
  "Selected order change orchestration is unavailable",
]) {
  assertContains(adapter, marker, `${adapterPath}: missing order-change safety marker ${marker}`);
}

for (const obsolete of [
  "fn order_change_context_error<E: std::fmt::Debug>(",
  "fn order_change_auth_context_error<E: std::fmt::Debug>(",
  "fn order_change_tenant_context_error<E: std::fmt::Debug>(",
]) {
  assertNotContains(
    adapter,
    obsolete,
    `${adapterPath}: type-only context helper must not require Debug: ${obsolete}`,
  );
}

for (const [variant, publicMessage] of [
  ["PortErrorKind::Validation", "Order change request is invalid"],
  ["PortErrorKind::NotFound", "Order resource was not found"],
  ["PortErrorKind::Conflict", "Order change conflicts with the current order state"],
  ["PortErrorKind::Forbidden", "Order change permission is required"],
  ["PortErrorKind::Unavailable", "Order change is temporarily unavailable"],
  ["PortErrorKind::Timeout", "Order change is temporarily unavailable"],
  ["PortErrorKind::InvariantViolation", "Order change could not be completed safely"],
]) {
  assertContains(adapter, variant, `${adapterPath}: typed owner mapping must cover ${variant}`);
  assertContains(adapter, publicMessage, `${adapterPath}: missing static public message ${publicMessage}`);
}

const contextErrorBody = functionBody(adapter, "order_change_context_error");
assertContains(
  contextErrorBody,
  "let error_type = std::any::type_name::<E>();",
  `${adapterPath}: framework context diagnostics must retain type only`,
);
assertContains(contextErrorBody, "error_type", `${adapterPath}: framework error type must be logged`);
for (const forbidden of ["error = ?error", "error = %error", "error = ?_error", "error = %_error"]) {
  assertNotContains(
    contextErrorBody,
    forbidden,
    `${adapterPath}: framework context diagnostics must not log complete errors`,
  );
}

const optionalContextBody = functionBody(adapter, "optional_order_change_request_context");
assertContains(
  optionalContextBody,
  "let error_type = std::any::type_name_of_val(&error);",
  `${adapterPath}: optional request-context failure must retain type only`,
);
for (const forbidden of ["error = ?error", "error = %error"]) {
  assertNotContains(
    optionalContextBody,
    forbidden,
    `${adapterPath}: optional request-context diagnostics must not log framework text`,
  );
}

const contextBody = functionBody(adapter, "order_change_port_context");
for (const marker of [
  "request.ok_or_else", "auth.tenant_id != tenant.id", "request.tenant_id != tenant.id",
  "user_id != auth.user_id", "has_effective_permission", "SharedModuleEffectivePolicyReader",
  "decision.module_slug == \"commerce\" && decision.enabled", "PortContext::new",
  "context.channel = request.channel_slug.clone()", "context.claims", ".with_deadline(",
]) assertContains(contextBody, marker, `${adapterPath}: trusted context is missing ${marker}`);
for (const [name, trait] of [
  ["selected_order_change_read_port", "OrderReadPort"],
  ["selected_order_change_command_port", "OrderPostOrderCommandPort"],
]) {
  const body = functionBody(adapter, name);
  assertContains(body, `shared_get::<Option<Arc<dyn ${trait}>>>()`, `${name}: authoritative optional host selection required`);
  assertNotContains(body, "OrderService::new", `${name}: forbidden native owner construction`);
}
const ownerBody = functionBody(adapter, "order_change_port_error");
for (const marker of [
  "order_change_request_context_facts(context.request_context)",
  "order_id_present", "order_id_non_nil", "order_change_id_present", "order_change_id_non_nil",
  "tenant_id_non_nil = !context.tenant.id.is_nil()", "actor_id_non_nil = !context.auth.user_id.is_nil()",
  "request_context_present = request_facts.request_context_present",
  "request_tenant_id_non_nil = ?request_facts.request_tenant_id_non_nil",
  "request_user_id_present = request_facts.request_user_id_present",
  "request_user_id_non_nil = ?request_facts.request_user_id_non_nil",
  "channel_id_present = request_facts.channel_id_present",
  "channel_id_non_nil = ?request_facts.channel_id_non_nil",
  "channel_slug_present = request_facts.channel_slug_present",
  "channel_slug_length = ?request_facts.channel_slug_length",
  "locale_present = request_facts.locale_present", "locale_length = ?request_facts.locale_length",
  "error_kind = ?error.kind", "owner_code_length = error.code.chars().count()",
  "retryable = error.retryable", "ServerFnError::new(public_message)",
]) assertContains(ownerBody, marker, `${adapterPath}: owner mapper missing ${marker}`);
for (const forbidden of [
  "error = ?error", "error = %error", "error.message", "error.to_string()",
  "tenant_id = %context.tenant.id", "actor_id = %context.auth.user_id",
  "order_id = ?context.order_id", "order_change_id = ?context.order_change_id",
  "request_tenant_id = ?request_tenant_id", "request_user_id = ?request_user_id",
  "channel_id = ?channel_id", "channel_slug = ?channel_slug", "locale = ?locale",
]) assertNotContains(ownerBody, forbidden, `${adapterPath}: owner diagnostics contain ${forbidden}`);

for (const functionName of [
  "commerce_admin_order_changes_native",
  "commerce_admin_apply_order_change_native",
  "commerce_admin_cancel_order_change_native",
]) {
  const body = functionBody(adapter, functionName);
  assertContains(body, "order_change_correlation_id", `${adapterPath}: ${functionName} needs a per-call correlation id`);
  assertContains(body, "order_change_auth_context_error", `${adapterPath}: ${functionName} must sanitize auth extraction`);
  assertContains(body, "order_change_tenant_context_error", `${adapterPath}: ${functionName} must sanitize tenant extraction`);
  assertContains(body, "optional_order_change_request_context", `${adapterPath}: ${functionName} must capture optional request attribution`);
  assertNotContains(body, ".map_err(ServerFnError::new)", `${adapterPath}: ${functionName} must not publish raw framework extraction errors`);
}

for (const [functionName, markers] of [
  ["fetch_order_changes_native_with_context", ["selected_order_change_read_port", "list_order_change_projections", "validate_order_change_projection_page"]],
  ["apply_order_change_native_with_context", ["selected_order_change_orchestration_from_host", "apply_order_change_with_owner_ports", "order_change_apply_key", "PAYMENTS_UPDATE", "order_change_orchestration_error"]],
  ["cancel_order_change_native_with_context", ["selected_order_change_command_port", "cancel_change(", "order_change_cancel_key", "validate_order_change_cancel_result"]],
]) {
  const body = functionBody(adapter, functionName);
  for (const marker of ["order_change_port_context", ...markers]) assertContains(body, marker, `${functionName}: missing ${marker}`);
  assertContains(body, "order_change_owner_error(", `${adapterPath}: ${functionName} must map typed owner errors`);
  assertNotContains(body, ".map_err(ServerFnError::new)", `${adapterPath}: ${functionName} must not publish raw owner errors`);
}
const production = adapter.split("#[cfg(test)]")[0];
const client = readRepo("crates/modules/rustok-commerce/admin/src/transport/native_server_adapter.rs");
for (const source of [production, client]) {
  assertNotContains(source, "rustok_order::", "Order native owner must be fixture-only");
  assertNotContains(source, "order_service_from_context", "retired native Order escape");
}
const manifest = readRepo("crates/modules/rustok-commerce/admin/Cargo.toml").split("[dev-dependencies]")[0];
assertNotContains(manifest, /^rustok-order\s*=/m, "native Order must be dev-only");
assertContains(manifest, "rustok-order-ports =", "Order ports dependency required");

for (const marker of [
  "struct PromotionRequestContextFacts",
  "fn promotion_request_context_facts(",
  "fn promotion_context_error",
  "fn promotion_port_error(",
  "ServerFnError::new(error.message)",
]) {
  assertContains(adapter, marker, `${adapterPath}: prior promotion safety marker must remain ${marker}`);
}

for (const forbidden of [
  "ServerFnError::new(error.to_string())",
  "ServerFnError::new(err.to_string())",
  "ServerFnError::new(other.to_string())",
  ".map_err(ServerFnError::new)",
]) {
  const orderSlice = adapter.slice(
    adapter.indexOf("// Order-change native boundary"),
    adapter.indexOf("// Shared response mapping"),
  );
  assertNotContains(orderSlice, forbidden, `${adapterPath}: unsafe order-change public conversion ${forbidden}`);
}

if (evidence.status !== "commerce_admin_order_change_native_error_safety_source_unvalidated") {
  fail(`${evidencePath}: source evidence must remain explicitly unvalidated`);
}
for (const [field, expected] of Object.entries({
  framework_error_type_only: true,
  framework_debug_bounds_removed: true,
  complete_framework_error_logged: false,
  runtime_identity_shape_only: true,
  owner_error_shape_only: true,
  complete_order_error_logged: false,
  raw_identity_values_logged: false,
  typed_order_errors_use_static_public_envelopes: true,
  promotion_safety_contract_is_preserved: true,
})) {
  if (evidence.source_claims?.[field] !== expected) {
    fail(`${evidencePath}: source_claims.${field} must be ${expected}`);
  }
}
for (const field of [
  "focused_verifier_executed",
  "aggregate_verifier_executed",
  "cargo_check_executed",
  "tests_executed",
  "runtime_failure_injection_executed",
  "mounted_http_parity_executed",
  "ci_executed",
]) {
  if (evidence.validation?.[field] !== false) {
    fail(`${evidencePath}: validation.${field} must remain false until execution evidence exists`);
  }
}
if (!Array.isArray(evidence.execution) || evidence.execution.length !== 0) {
  fail(`${evidencePath}: execution must remain empty`);
}

if (review.status !== "commerce_admin_order_change_native_error_safety_source_reviewed_unvalidated") {
  fail(`${reviewPath}: source review must remain explicitly unvalidated`);
}
for (const field of [
  "framework_error_text_removed",
  "framework_debug_bounds_removed",
  "runtime_identity_values_removed",
  "owner_error_text_removed",
  "owner_identity_values_removed",
  "owner_error_shape_reviewed",
  "public_envelopes_preserved",
  "promotion_native_safety_markers_preserved",
]) {
  if (review.review?.[field] !== true) {
    fail(`${reviewPath}: review.${field} must be true`);
  }
}

assertContains(doc, "Status: `source-complete / unvalidated`", `${docPath}: historical source status must remain explicit`);
assertContains(doc, "complete framework extraction errors are not logged", `${docPath}: framework diagnostic policy`);
assertContains(doc, "no longer require a `Debug`", `${docPath}: type-only helper contract`);
assertContains(doc, "complete `PortError` and identity values are not logged", `${docPath}: owner diagnostic policy`);

if (failures.length > 0) {
  console.error("Commerce admin order-change native diagnostic-safety check failed:");
  failures.forEach((failure) => console.error(`✗ ${failure}`));
  process.exit(Math.min(failures.length, 255));
}

console.log("✔ Commerce admin order-change native diagnostics use correlation-safe shape only; execution evidence remains open");
