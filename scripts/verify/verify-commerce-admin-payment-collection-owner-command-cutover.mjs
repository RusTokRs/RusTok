#!/usr/bin/env node

import { readOwnerPortSource } from "./lib/order-payment-port-source.mjs";
import fs from "node:fs";
import path from "node:path";

const root = process.cwd();
const readDirect = (file) => fs.readFileSync(path.join(root, file), "utf8");
const read = (file) => readOwnerPortSource(readDirect, file);
const requireText = (source, text, label) => {
  if (!source.includes(text)) {
    throw new Error(`missing ${label}: ${text}`);
  }
};
const forbidText = (source, text, label) => {
  if (source.includes(text)) {
    throw new Error(`forbidden ${label}: ${text}`);
  }
};

const mounted = read("crates/modules/rustok-commerce/src/controllers/admin/payments_owner_reads.rs");
const adminModule = read("crates/modules/rustok-commerce/src/controllers/admin/mod.rs");
const portable = readDirect("crates/modules/rustok-payment/ports/src/admin_collection_command.rs");
const host = read("apps/server/src/services/commerce_provider_runtime.rs");
const httpRuntime = read("crates/modules/rustok-commerce/src/controllers/mod.rs");
const paymentLib = read("crates/modules/rustok-payment/src/lib.rs");
const ownerCommand = read("crates/modules/rustok-payment/src/admin_collection_command.rs");
const plan = read("crates/modules/rustok-commerce/docs/implementation-plan.md");


requireText(paymentLib, "mod admin_collection_command;", "Payment admin collection command module");
requireText(paymentLib, "in_process_payment_admin_collection_command_port", "owner factory export");
requireText(ownerCommand, "pub trait PaymentAdminCollectionCommandPort", "Payment owner command port");
requireText(portable, "pub struct PaymentAdminCollectionCommandRuntime", "Payment owner command runtime");
requireText(ownerCommand, "context.require_policy(PortCallPolicy::write())", "write-port admission");
requireText(ownerCommand, "PaymentService::new(db.clone())", "owner-local Payment service construction");
requireText(ownerCommand, "PaymentProviderOperationJournal::new(db)", "owner-local provider journal construction");
requireText(ownerCommand, ".execute_authorize(provider_id, request)", "owner authorize provider execution");
requireText(ownerCommand, ".execute_capture(provider_id, request)", "owner capture provider execution");
requireText(ownerCommand, ".execute_cancel(provider_id, request)", "owner cancel provider execution");

for (const key of [
  'format!("payment_collection:{}:authorize", collection.id)',
  'format!("payment_collection:{}:capture", collection.id)',
  'format!("payment_collection:{}:cancel", collection.id)',
]) {
  requireText(ownerCommand, key, `canonical provider journal key ${key}`);
}
for (const operation of [
  '"operation": "authorize_payment_collection"',
  '"operation": "capture_payment_collection"',
  '"operation": "cancel_payment_collection"',
]) {
  requireText(ownerCommand, operation, `legacy provider request metadata ${operation}`);
}
requireText(ownerCommand, 'format!("payment_collection:{}:authorize", request.collection_id)', "durable authorize identity recovery");
requireText(ownerCommand, "PROVIDER_OPERATION_RECONCILIATION_REQUIRED", "reconciliation adoption");
requireText(ownerCommand, ".mark_reconciliation_required(", "reconciliation checkpointing");
requireText(ownerCommand, "payment provider outcome requires reconciliation", "bounded reconciliation error");
forbidText(ownerCommand, "source.to_string()", "raw provider error persistence");
forbidText(ownerCommand, "error.to_string()", "raw owner error persistence");

for (const call of [
  ".authorize_payment_collection(",
  ".capture_payment_collection(",
  ".cancel_payment_collection(",
]) {
  requireText(mounted, ".payment_admin_collection_command_port()", "mounted Payment command runtime access");
  requireText(mounted, call, `mounted Payment owner command ${call}`);
}
requireText(mounted, "Permission::PAYMENTS_UPDATE", "payment update permission preservation");
requireText(mounted, '.with_idempotency_key(idempotency_key)', "caller transport write identity");
requireText(mounted, ".with_deadline(std::time::Duration::from_secs(2))", "bounded command deadline");
requireText(mounted, "request_context.channel_slug.as_deref()", "channel propagation");
forbidText(mounted, "PaymentOrchestrationService::new", "Commerce orchestration construction in mounted adapter");
forbidText(mounted, "PaymentService::new", "concrete Payment service construction in mounted adapter");

requireText(httpRuntime, "rustok_payment_ports::PaymentAdminCollectionCommandRuntime", "portable command runtime field");
requireText(httpRuntime, "selected_payment_admin_collection_command_from_host(runtime)", "host-selected command runtime preference");
requireText(host, "rustok_payment::in_process_payment_admin_collection_command_port(", "owner adapter only in host");
requireText(portable, "pub fn selected_command_port", "withdrawable public capability");
forbidText(adminModule, "payments_legacy", "duplicate native HTTP handler");
forbidText(mounted, "payments_legacy", "duplicate native HTTP handler export");
requireText(
  plan,
  "- [ ] Move remaining mounted Commerce REST/GraphQL construction of Product, Order,\n  Payment, and Fulfillment concrete services behind host-composed owner ports.",
  "canonical topology item remains open",
);




console.log("commerce admin Payment collection owner-command cutover source guard: OK");
