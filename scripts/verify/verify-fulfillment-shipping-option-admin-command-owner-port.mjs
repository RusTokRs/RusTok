#!/usr/bin/env node

import { readFileSync } from 'node:fs';

const read = (path) => readFileSync(path, 'utf8');
const failures = [];
const need = (source, marker, label) => {
  if (!source.includes(marker)) failures.push(`${label}: missing ${marker}`);
};
const forbid = (source, marker, label) => {
  if (source.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
};

const owner = read('crates/modules/rustok-fulfillment/src/shipping_option_admin_command.rs');
const commandContract = read('crates/modules/rustok-fulfillment/ports/src/shipping_option_commands.rs');
const lib = read('crates/modules/rustok-fulfillment/src/lib.rs');
const runtime = read('crates/modules/rustok-commerce/src/controllers/mod.rs');
const consumer = read('crates/modules/rustok-commerce/src/controllers/admin/shipping.rs');
const plan = read('crates/modules/rustok-commerce/docs/implementation-plan.md');



need(commandContract, 'pub trait ShippingOptionAdminCommandPort: Send + Sync', 'published Fulfillment command port');
need(commandContract, 'pub struct ShippingOptionAdminCommandRuntime', 'portable runtime binding');
need(commandContract, 'pub fn unavailable() -> Self', 'closed writer');
forbid(commandContract, 'DatabaseConnection', 'portable writer cannot construct storage');
const portableWriter = read('crates/modules/rustok-fulfillment/ports/src/shipping_option_commands/registered.rs');
for (const marker of ['context.require_policy(PortCallPolicy::write())?', 'context.claims.contains(&permission.to_string())', 'option.tenant_id != tenant', 'target.is_some_and(|id| option.id != id)', 'active.is_some_and(|active| option.active != active)']) need(portableWriter, marker, 'portable writer admission/result validation');


const host = read('apps/server/src/services/commerce_provider_runtime.rs');
const manifest = read('crates/modules/rustok-fulfillment/ports/Cargo.toml');
const nativeBinding = host.indexOf('.shared_get::<ShippingOptionAdminCommandBinding>()');
const cachedWriter = host.indexOf('.shared_get::<ShippingOptionAdminCommandRuntime>()');
if (nativeBinding < 0 || cachedWriter <= nativeBinding) {
  failures.push('registered writer must precede cached and embedded writers');
}
for (const exported of [
  'pub struct ShippingOptionAdminCommandBinding',
  'pub fn register(',
  'fulfillment.shipping_option_writer_already_registered',
]) need(commandContract, exported, 'single native writer registration');
if (/^rustok-(commerce|fulfillment)\s*=|^sea-orm\s*=/m.test(manifest)) {
  failures.push('the public command crate must not depend on an engine or database');
}

for (const marker of [
  'async fn create_shipping_option(',
  'async fn update_shipping_option(',
  'async fn deactivate_shipping_option(',
  'async fn reactivate_shipping_option(',
  'service: FulfillmentService',
  'FulfillmentService::new(db)',
  'context.require_policy(PortCallPolicy::write())',
  'idempotency::admit(',
  'idempotency::OwnerOperationScope::Tenant(tenant_id)',
  'Admission::Replay(value)',
  'idempotency::complete(&txn, lease, &created)',
  'fail_receipt(',
  'create_shipping_option_in_txn(',
  'enum ShippingOptionAdminCommand',
  'async fn execute_idempotent_command(',
  'ShippingOptionAdminCommand::Create(request)',
  'ShippingOptionAdminCommand::Update(request)',
  'ShippingOptionAdminCommand::Deactivate(request)',
  'ShippingOptionAdminCommand::Reactivate(request)',
  '.update_shipping_option_in_txn(',
  '.set_shipping_option_active_in_txn(',
  'idempotency::complete(&txn, lease, &response)',
  'Uuid::parse_str(&context.tenant_id)',
  'PortError::validation(',
  'PortError::not_found(',
  'PortError::conflict(',
  'PortError::unavailable(',
  'fulfillment.shipping_option_not_found',
  'fulfillment.database_unavailable',
  'error_variant = fulfillment_error_variant(&error)',
]) need(owner, marker, 'shipping option owner command capability');

for (const marker of [
  'context.require_write_semantics()',
  'error = ?error',
  'error.to_string()',
]) {
  forbid(owner, marker, 'shipping option owner bounded replay/diagnostic contract');
}

for (const marker of [
  'service.create_shipping_option(tenant_id, request.input)',
]) {
  forbid(owner, marker, 'shipping option create must use durable owner receipt');
}

for (const marker of [
  'mod shipping_option_admin_command;',
  'ShippingOptionAdminCommandPort, ShippingOptionAdminCommandRuntime',
  'in_process_shipping_option_admin_command_port',
]) need(lib, marker, 'fulfillment public export');

for (const marker of [
  'rustok_fulfillment_ports::ShippingOptionAdminCommandRuntime',
  'fn shipping_option_admin_command_port(',
  'selected_shipping_option_admin_command_from_host(runtime)',
]) need(runtime, marker, 'commerce HTTP runtime selection');

for (const marker of [
  '.shipping_option_admin_command_port()',
  '.create_shipping_option(command_context.clone(), request)',
  '.update_shipping_option(command_context.clone(), request)',
  '.deactivate_shipping_option(command_context.clone(), request)',
  '.reactivate_shipping_option(command_context.clone(), request)',
  'require_idempotency_key(&headers)',
  'admin_shipping_option_command_port_context(',
]) need(consumer, marker, 'mounted consumer owner-port cutover');

for (const marker of [
  'FulfillmentService::new(runtime.db_clone())\n        .create_shipping_option',
  'FulfillmentService::new(runtime.db_clone())\n        .update_shipping_option',
  'FulfillmentService::new(runtime.db_clone())\n        .deactivate_shipping_option',
  'FulfillmentService::new(runtime.db_clone())\n        .reactivate_shipping_option',
]) forbid(consumer, marker, 'mounted consumer concrete owner construction');

need(
  plan,
  '- [ ] Move remaining mounted Commerce REST/GraphQL construction of Product, Order,',
  'canonical ecommerce topology P0 remains open',
);

for (const marker of [
  'self.service.update_shipping_option(tenant_id, request.shipping_option_id, request.input)',
  'self.service.deactivate_shipping_option(tenant_id, request.shipping_option_id)',
  'self.service.reactivate_shipping_option(tenant_id, request.shipping_option_id)',
]) {
  forbid(owner, marker, 'shipping option admin command must use the durable transaction owner boundary');
}


if (failures.length > 0) {
  console.error('[verify-fulfillment-shipping-option-admin-command-owner-port] FAIL');
  failures.forEach((failure) => console.error(`- ${failure}`));
  process.exit(1);
}

console.log('[verify-fulfillment-shipping-option-admin-command-owner-port] PASS');
