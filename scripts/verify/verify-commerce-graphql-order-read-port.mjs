#!/usr/bin/env node
import { readFileSync, existsSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`) : new URL('../../', import.meta.url);
const read = name => readFileSync(new URL(name, root), 'utf8');
const runtime = read('crates/modules/rustok-commerce/src/graphql_runtime.rs');
const source = read('crates/modules/rustok-commerce/src/graphql/safe_query/source.rs');
const query = read('crates/modules/rustok-commerce/src/graphql/query.rs');
const boundary = read('crates/modules/rustok-commerce/src/graphql/safe_query/query_error_boundary.rs');
const owner = read('crates/modules/rustok-order/src/order_read.rs');
const ports = read('crates/modules/rustok-order/ports/src/order_read.rs');
const note = read('crates/modules/rustok-commerce/docs/graphql-order-read-port.md');
const host = read('apps/server/src/services/commerce_provider_runtime.rs');
const failures = [];
const need = (content, marker, label) => { if (!content.includes(marker)) failures.push(`${label}: missing ${marker}`); };
const forbid = (content, marker, label) => { if (content.includes(marker)) failures.push(`${label}: forbidden ${marker}`); };

if (existsSync(new URL('crates/modules/rustok-commerce/src/graphql/safe_query/source/rustok_order_shim.rs', root)))
  failures.push('retired native error compatibility facade still exists');
for (const marker of ['rustok_order_shim', 'OrderService::new(', 'OrderError::'])
  for (const [content, label] of [[source, 'safe query source'], [query, 'direct query'], [boundary, 'query boundary']])
    forbid(content, marker, label);
for (const marker of ['CURRENT_COMMERCE_ORDER_READ_RUNTIME', 'CURRENT_COMMERCE_ORDER_READ_CALL_CONTEXT', 'order_read_runtime_for_current_graphql_scope'])
  forbid(runtime, marker, 'retired task-local Order read');
for (const marker of [
  'pub(crate) fn order_read_runtime_from_context(', 'ctx.data_opt::<CommerceGraphqlRuntimeData>()',
  'ctx.data_opt::<GraphqlRuntimeInputs>()', 'host.shared_get::<Option<OrderRead>>()',
  'ctx.data_opt::<Option<OrderRead>>()', 'CommerceOrderReadRuntime::unavailable',
]) need(runtime, marker, 'direct selected capability');
for (const marker of ['host.shared_get::<Option<Read>>()', 'registry.contains("order")',
  'host.with_shared_value(selected).with_shared_value(runtime)', 'in_process_order_read_port_with_runtime('])
  need(host, marker, 'host selection and explicit absence');
for (const marker of [
  'order_read_runtime_from_context(ctx).order_read_port()', 'ctx.data_opt::<AuthContext>()',
  'PortActor::user(auth.user_id.to_string())', 'ctx.data_opt::<RequestContext>()',
  'request.channel_slug.as_deref()', 'request.locale.as_str()',
  '.with_deadline(std::time::Duration::from_secs(2))',
  'Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => return Ok(None)',
  'order_query_port_error(&context, OPERATION, error)',
  'current_tenant_scope(ctx, Some(tenant_id), "Order detail reads")',
]) need(query, marker, 'actual resolver context and typed error');
for (const [method, proof] of [
  ['read_order_projection', 'validate_order_projection_response'],
  ['list_order_projections', 'validate_order_projection_page'],
  ['read_order_return_projection', 'validate_order_return_projection_response'],
  ['list_order_return_projections', 'validate_order_return_projection_page'],
  ['read_order_change_projection', 'validate_order_change_projection_response'],
  ['list_order_change_projections', 'validate_order_change_projection_page'],
]) {
  need(query, `.${method}(`, 'direct Order port operation');
  need(query, `${proof}(`, 'consumer exact scope');
  need(owner, `${proof}(`, 'owner exact scope');
  need(ports, `pub fn ${proof}(`, 'portable shared proof');
}
for (const marker of ['pub struct UnavailableOrderReadPort', 'validate_page_ids(', 'item.tenant_id == tenant_id', 'item.customer_id == Some(customer)', 'item.order_id == order', 'seen.insert(id)'])
  need(ports, marker, 'portable shared scope');
for (const marker of ['pub(crate) fn order_query_port_error(', 'owner_code_length', 'tenant_id_length', 'actor_id_length', 'error.retryable'])
  need(boundary, marker, 'typed bounded Order error');
for (const marker of ['direct selected', 'explicit absence', 'validated `AuthContext`'])
  need(note, marker, 'current owner documentation');
if (failures.length) {
  console.error('Commerce GraphQL direct Order read verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}
console.log('✔ Commerce GraphQL Order reads use direct selected ports, exact scope proof and typed errors; no compatibility shim or fallback');
