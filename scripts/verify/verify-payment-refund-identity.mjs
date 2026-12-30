#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function read(relativePath) {
  const absolute = path.join(repoRoot, relativePath);
  if (!existsSync(absolute)) {
    failures.push(`${relativePath}: file is missing`);
    return "";
  }
  return readFileSync(absolute, "utf8");
}

function readJson(relativePath) {
  const source = read(relativePath);
  if (!source) return {};
  try {
    return JSON.parse(source);
  } catch (error) {
    failures.push(`${relativePath}: invalid JSON (${error.message})`);
    return {};
  }
}

function requireMarker(source, marker, message) {
  if (!source.includes(marker)) failures.push(message);
}

function forbidMarker(source, marker, message) {
  if (source.includes(marker)) failures.push(message);
}

const migrationPath =
  "crates/modules/rustok-payment/src/migrations/m20260714_000119_require_refund_creation_identity.rs";
const migrationRegistryPath = "crates/modules/rustok-payment/src/migrations/mod.rs";
const refundServicePath = "crates/modules/rustok-payment/src/services/refund_creation.rs";
const legacyPaymentServicePath = "crates/modules/rustok-payment/src/services/payment.rs";
const ownerRefundCommandPath = "crates/modules/rustok-payment/src/admin_refund_command.rs";
const orderChangePath = "crates/modules/rustok-commerce/src/services/order_change_orchestration.rs";
const restPath = "crates/modules/rustok-commerce/src/controllers/admin/payments_owner_reads.rs";
const graphqlPath =
  "crates/modules/rustok-commerce/src/graphql/mutations/provider_operations.rs";
const graphqlReturnPath =
  "crates/modules/rustok-commerce/src/services/return_completion_orchestration.rs";
const graphqlParityPath =
  "crates/modules/rustok-commerce/tests/graphql_runtime_parity_test/main.rs";
const adminReturnPath = "crates/modules/rustok-commerce/src/controllers/admin/returns.rs";
const schemaSmokePath = "crates/utils/rustok-migrations/tests/ecommerce_schema_smoke.rs";
const paymentRegistryPath = "crates/modules/rustok-payment/contracts/payment-fba-registry.json";
const packagePath = "package.json";
const planPath = "crates/modules/rustok-commerce/docs/implementation-plan.md";

const migration = read(migrationPath);
const migrationRegistry = read(migrationRegistryPath);
const refundService = read(refundServicePath);
const legacyPaymentService = read(legacyPaymentServicePath);
const ownerRefundCommand = read(ownerRefundCommandPath);
const orderChange = read(orderChangePath);
const rest = read(restPath);
const graphql = read(graphqlPath);
const graphqlReturn = read(graphqlReturnPath);
const graphqlParity = read(graphqlParityPath);
const adminReturn = read(adminReturnPath);
const schemaSmoke = read(schemaSmokePath);
const paymentRegistry = readJson(paymentRegistryPath);
const packageJson = read(packagePath);
const plan = read(planPath);

for (const marker of [
  "ALTER COLUMN creation_key SET NOT NULL",
  "refund creation identity is required",
  "creation_request_hash",
  "legacy:",
]) {
  requireMarker(migration, marker, `${migrationPath}: missing ${marker}`);
}
requireMarker(
  migrationRegistry,
  "m20260714_000119_require_refund_creation_identity",
  `${migrationRegistryPath}: migration 000119 is not registered`,
);
for (const marker of [
  "pub async fn create_or_replay",
  "refund_request_hash",
  "find_by_creation_key",
  "UniqueConstraintViolation",
]) {
  requireMarker(refundService, marker, `${refundServicePath}: missing ${marker}`);
}
forbidMarker(
  legacyPaymentService,
  "pub async fn create_refund(",
  `${legacyPaymentServicePath}: legacy identity-less refund creation API must not exist`,
);
forbidMarker(
  legacyPaymentService,
  "CreateRefundInput",
  `${legacyPaymentServicePath}: PaymentService must not own refund creation input`,
);
for (const marker of [
  "impl PaymentAdminRefundCommandPort", "PaymentRefundCreationService",
  ".create_or_replay(", "request.creation_key",
]) {
  requireMarker(ownerRefundCommand, marker, `${ownerRefundCommandPath}: missing ${marker}`);
}
requireMarker(orderChange, 'format!("order_change:{change_id}:difference_refund")',
  `${orderChangePath}: order-change stable refund identity`);
requireMarker(
  rest,
  "refund_creation_key(&headers)?",
  `${restPath}: REST refund must require Idempotency-Key`,
);
requireMarker(
  rest,
  "payment_admin_refund_command_port",
  `${restPath}: REST refund must use refund port`,
);
for (const operation of [".complete_refund(", ".cancel_refund("]) {
  requireMarker(
    rest,
    operation,
    `${restPath}: REST refund write surface is missing ${operation}`,
  );
}
forbidMarker(
  rest,
  "PaymentService::new(runtime.db_clone())\n        .complete_refund(",
  `${restPath}: REST complete_refund must not use legacy PaymentService directly`,
);
forbidMarker(
  rest,
  "PaymentService::new(runtime.db_clone())\n        .cancel_refund(",
  `${restPath}: REST cancel_refund must not use legacy PaymentService directly`,
);
requireMarker(
  graphql,
  "idempotency_key: String",
  `${graphqlPath}: GraphQL refund must require idempotencyKey`,
);
requireMarker(
  graphql,
  "refund_command_port()",
  `${graphqlPath}: GraphQL refund must use explicit refund command port`,
);
requireMarker(
  graphqlParity,
  'idempotencyKey: "graphql-refund-{step}"',
  `${graphqlParityPath}: runtime parity refund helper must pass deterministic idempotencyKey`,
);
requireMarker(
  graphqlReturn,
  'format!("order_return:{return_id}:refund")',
  `${graphqlReturnPath}: GraphQL return refund identity drift`,
);
forbidMarker(
  rest,
  ".create_refund(tenant.id, id, input)",
  `${restPath}: REST must not call legacy refund creation`,
);
forbidMarker(
  graphql,
  "PaymentService::new(db.clone())\n        .create_refund(",
  `${graphqlPath}: GraphQL must not call legacy refund creation`,
);
requireMarker(
  schemaSmoke,
  "PaymentRefundCreationService",
  `${schemaSmokePath}: migrated-schema smoke must use the refund owner service`,
);
forbidMarker(
  schemaSmoke,
  ".create_refund(\n",
  `${schemaSmokePath}: migrated-schema smoke must not call removed refund API`,
);

const refundContract = paymentRegistry.refund_creation;
if (
  refundContract?.owner_service !== "PaymentRefundCreationService" ||
  refundContract?.operation !== "create_or_replay" ||
  refundContract?.public_identity_required !== true ||
  refundContract?.legacy_identityless_owner_api_present !== false
) {
  failures.push(`${paymentRegistryPath}: refund creation owner contract drift`);
}
for (const assertion of [
  "creation_identity_required",
  "canonical_request_hash",
  "same_key_same_payload_replayed",
  "same_key_different_payload_rejected",
  "concurrent_same_key_single_identity",
  "identityless_database_insert_rejected",
]) {
  const refundCase = paymentRegistry.contract_tests?.cases?.find(
    (entry) => entry.operation === "create_or_replay_refund",
  );
  if (!refundCase?.assertions?.includes(assertion)) {
    failures.push(`${paymentRegistryPath}: refund contract case missing ${assertion}`);
  }
}
const stripeAdapter = paymentRegistry.provider_spi?.adapters?.find(
  (entry) => entry.provider_id === "stripe",
);
if (
  stripeAdapter?.credential_scope !== "tenant" ||
  stripeAdapter?.status !== "source_registered_not_compiled_or_executed"
) {
  failures.push(`${paymentRegistryPath}: Stripe source/evidence status drift`);
}

requireMarker(
  packageJson,
  '"verify:payment:refund-identity"',
  `${packagePath}: refund identity verifier script is not registered`,
);
requireMarker(
  packageJson,
  "npm run verify:payment:refund-identity",
  `${packagePath}: aggregate verification must run refund identity guard`,
);
requireMarker(
  plan,
  "refund `creation_key`",
  `${planPath}: main plan must track refund creation identity`,
);
requireMarker(
  plan,
  "verify-payment-refund-identity.mjs",
  `${planPath}: main plan must list refund identity verifier`,
);
requireMarker(
  plan,
  "- [x] Update the legacy GraphQL runtime parity refund mutation helper to pass",
  `${planPath}: runtime parity refund identity task must be marked complete`,
);

if (failures.length > 0) {
  console.error("payment refund identity verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("payment refund identity verification passed");
