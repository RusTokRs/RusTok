#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

import {
  readCommerceFulfillmentQueryShimSource,
  readCommerceSafeQuerySource,
} from './lib/commerce-safe-query-source.mjs';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');

const query = read('crates/modules/rustok-commerce/src/graphql/query.rs');
const facade = readCommerceSafeQuerySource(read);
const shim = readCommerceFulfillmentQueryShimSource(read);
const graphqlRuntime = read('crates/modules/rustok-commerce/src/graphql_runtime.rs');
const commerceCargo = read('crates/modules/rustok-commerce/Cargo.toml');
const lifecycleContract = read('crates/modules/rustok-fulfillment/ports/src/lifecycle_read.rs');
const lifecycleOwner = read('crates/modules/rustok-fulfillment/src/fulfillment_read.rs');
const serverComposition = read('apps/server/src/services/commerce_provider_runtime.rs');
const serverSchema = read('apps/server/src/graphql/schema.rs');
const failures = [];

const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const between = (source, start, end, label) => {
  const startIndex = source.indexOf(start);
  const endIndex = source.indexOf(end, startIndex + start.length);
  if (startIndex < 0 || endIndex < 0) {
    failures.push(`${label}: unable to isolate source block`);
    return '';
  }
  return source.slice(startIndex, endIndex);
};

const constructor = between(
  shim,
  'pub fn new(db: DatabaseConnection) -> Self {',
  'pub async fn get_fulfillment(',
  'facade constructor',
);
const fulfillmentLookup = between(
  shim,
  'pub async fn get_fulfillment(',
  'pub async fn list_fulfillments(',
  'fulfillment lookup',
);
const fulfillmentList = between(
  shim,
  'pub async fn list_fulfillments(',
  'pub async fn find_by_order(',
  'fulfillment list',
);
const fulfillmentLatest = between(
  shim,
  'pub async fn find_by_order(',
  'pub(super) fn fulfillment_query_context(',
  'fulfillment latest',
);
const fulfillmentContext = between(
  shim,
  'pub(super) fn fulfillment_query_context(',
  'fn with_current_graphql_public_channel(',
  'fulfillment lifecycle context',
);
const channelContextHelper = between(
  shim,
  'fn with_current_graphql_public_channel(',
  'pub(super) fn map_fulfillment_port_error(',
  'fulfillment channel context helper',
);
const fulfillmentCallContext = between(
  graphqlRuntime,
  'pub(crate) struct CommerceFulfillmentReadCallContext {',
  'tokio::task_local! {',
  'fulfillment request call context',
);
const fulfillmentLookupQuery = between(
  query,
  'async fn fulfillment(',
  'async fn fulfillments(',
  'mounted fulfillment lookup query',
);
const fulfillmentListQuery = between(
  query,
  'async fn fulfillments(',
  '/// Catalog-authoritative admin product detail.',
  'mounted fulfillment list query',
);
const orderQuery = between(
  query,
  'async fn order(',
  'async fn orders(',
  'mounted admin order query',
);
const portBoundary = shim.slice(shim.indexOf('pub(super) fn map_fulfillment_port_error('));
if (!portBoundary) failures.push('unable to isolate fulfillment port boundary');

for (const [source, value, label] of [
  [facade, 'mod rustok_fulfillment_shim;', 'private fulfillment facade'],
  [query, 'rustok_fulfillment_shim as rustok_fulfillment', 'safe fulfillment routing'],
  [shim, 'fulfillment_reads: Arc<dyn FulfillmentReadPort>', 'lifecycle port field'],
  [shim, 'pub enum FulfillmentError {', 'typed shim error'],
  [shim, 'Public(BoundaryError)', 'typed public variant'],
  [shim, 'pub(crate) fn to_string(self) -> BoundaryError', 'typed source bridge'],
]) requireText(source, value, label);

for (const [value, label] of [
  ['fulfillment_lifecycle_read_runtime_for_current_graphql_scope', 'lifecycle scoped runtime'],
  ['fulfillment_lifecycle_runtime.fulfillment_read_port()', 'lifecycle port injection'],
]) requireText(constructor, value, label);
for (const value of [
  '::rustok_fulfillment::FulfillmentService::new(db)',
  'in_process_fulfillment_read_port',
]) forbidText(shim, value, 'private facade concrete read construction');

for (const [source, value, label] of [
  [fulfillmentLookup, 'FulfillmentResult<FulfillmentResponse>', 'fulfillment result'],
  [fulfillmentLookup, '.read_fulfillment_projection(', 'owner fulfillment lookup'],
  [fulfillmentLookup, 'ReadFulfillmentProjectionRequest { fulfillment_id: id }', 'typed fulfillment request'],
  [fulfillmentList, 'ListFulfillmentsInput {', 'list compatibility input'],
  [fulfillmentList, '.list_fulfillment_projections(', 'owner fulfillment list'],
  [fulfillmentList, 'ListFulfillmentProjectionsRequest {', 'typed list request'],
  [fulfillmentList, 'Ok((page_result.items, page_result.total))', 'list compatibility result'],
  [fulfillmentListQuery, 'has_next: page < total.div_ceil(per_page),', 'overflow-safe fulfillment pagination'],
  [fulfillmentLatest, '.find_latest_fulfillment_by_order_projection(', 'owner latest operation'],
  [fulfillmentLatest, 'FindLatestFulfillmentByOrderProjectionRequest { order_id }', 'typed latest request'],
]) requireText(source, value, label);

for (const [source, value, label] of [
  [fulfillmentContext, 'pub(super) fn fulfillment_query_context(', 'lifecycle context builder'],
  [fulfillmentContext, 'graphql-fulfillment-lifecycle:{query_field}:{operation}:{resource}', 'lifecycle correlation'],
  [fulfillmentContext, 'with_deadline(std::time::Duration::from_secs(2))', 'read deadline'],
  [fulfillmentContext, 'with_current_graphql_public_channel(', 'fulfillment channel attachment'],
  [fulfillmentContext, 'PortActor::service("rustok-commerce.graphql-query-fulfillments")', 'lifecycle actor'],
  [channelContextHelper, 'fulfillment_read_call_context_for_current_graphql_scope()', 'scoped channel read'],
  [channelContextHelper, 'Some(channel) => context.with_channel(channel)', 'port channel propagation'],
  [channelContextHelper, 'None => context', 'standalone no-channel fallback'],
]) requireText(source, value, label);
for (const value of [
  'RequestContext',
  'channel_slug',
  'public_channel_slug_from_request',
]) forbidText(channelContextHelper, value, 'private facade request-context ownership');
const channelHelperReferences = shim.match(/with_current_graphql_public_channel\(/g) ?? [];
if (channelHelperReferences.length !== 2) {
  failures.push(
    `expected one helper plus one fulfillment context application, found ${channelHelperReferences.length}`,
  );
}

for (const [value, label] of [
  ['fn map_fulfillment_port_error(', 'lifecycle mapper'],
  ['if matches!(&error.kind, PortErrorKind::NotFound)', 'optional not-found'],
  ['FulfillmentError::Public(BoundaryError::Public {', 'typed public mapping'],
  ['PortErrorKind::Forbidden', 'forbidden classification'],
  ['PortErrorKind::InvariantViolation', 'invariant classification'],
  ['"FULFILLMENT_ACCESS_DENIED"', 'forbidden code'],
  ['"FULFILLMENT_OPERATION_FAILED"', 'invariant code'],
  ['struct FulfillmentQueryDiagnosticError;', 'redacted diagnostic token'],
  ['formatter.write_str("redacted")', 'redacted diagnostic Debug'],
  ['fn fulfillment_query_context_facts(', 'bounded context facts'],
  ['fn optional_uuid_shape(', 'resource shape helper'],
  ['tenant_id_length = facts.tenant_id_length', 'tenant length logging'],
  ['actor_kind = facts.actor_kind', 'actor kind logging'],
  ['actor_id_length = facts.actor_id_length', 'actor length logging'],
  ['correlation_id_length = facts.correlation_id_length', 'correlation length logging'],
  ['channel_present = facts.channel_present', 'channel presence logging'],
  ['channel_length = ?facts.channel_length', 'channel length logging'],
  ['deadline_ms = ?facts.deadline_ms', 'deadline logging'],
  ['fulfillment_id_shape', 'fulfillment shape logging'],
  ['order_id_shape', 'order shape logging'],
  ['owner_code = %error.code', 'owner code logging'],
  ['owner_message_presence', 'owner message presence logging'],
  ['owner_message_length', 'owner message length logging'],
  ['tracing::error!(', 'technical severity'],
  ['tracing::warn!(', 'ordinary rejection severity'],
]) requireText(portBoundary, value, label);
for (const value of [
  'error = ?error',
  'correlation_id = %context.correlation_id',
  'tenant_id = %context.tenant_id',
  'actor = ?context.actor',
  'channel = %',
  'fulfillment_id = ?fulfillment_id',
  'order_id = ?order_id',
  'owner_kind = ?error.kind',
  'public_message,',
]) forbidText(portBoundary, value, 'raw fulfillment query diagnostic');
for (const value of ['impl std::fmt::Display', 'impl Display', 'format!("{}", self.0)']) {
  forbidText(shim, value, 'typed boundary text serialization');
}

for (const [source, value, label] of [
  [graphqlRuntime, 'pub struct CommerceFulfillmentLifecycleReadRuntime {', 'lifecycle runtime'],
  [graphqlRuntime, 'pub(crate) struct CommerceFulfillmentReadCallContext {', 'fulfillment call context'],
  [fulfillmentCallContext, 'channel: Option<String>', 'bounded channel storage'],
  [fulfillmentCallContext, '.data_opt::<RequestContext>()', 'trusted request context'],
  [fulfillmentCallContext, '.and_then(crate::storefront_channel::public_channel_slug_from_request)', 'normalized public channel'],
  [fulfillmentCallContext, 'pub(crate) fn channel(&self) -> Option<&str>', 'channel accessor'],
  [graphqlRuntime, 'tokio::task_local! {', 'task-local scope'],
  [graphqlRuntime, 'CURRENT_COMMERCE_FULFILLMENT_LIFECYCLE_READ_RUNTIME', 'lifecycle scope identity'],
  [graphqlRuntime, 'CURRENT_COMMERCE_FULFILLMENT_READ_CALL_CONTEXT', 'fulfillment call scope identity'],
  [graphqlRuntime, 'CommerceFulfillmentReadCallContext::from_extension_context(ctx)', 'request channel derivation'],
  [graphqlRuntime, 'CURRENT_COMMERCE_FULFILLMENT_READ_CALL_CONTEXT.scope(', 'request channel scoping'],
  [graphqlRuntime, 'fulfillment_read_call_context_for_current_graphql_scope', 'scoped channel accessor'],
  [graphqlRuntime, 'runtime_data.fulfillment_lifecycle_read_runtime()', 'lifecycle scope value'],
  [graphqlRuntime, 'CommerceFulfillmentLifecycleReadRuntime::in_process(db)', 'standalone fallback'],
  [graphqlRuntime, '.shared_get::<CommerceFulfillmentLifecycleReadRuntime>()', 'manifest host selection'],
  [serverComposition, 'shared_get::<CommerceFulfillmentLifecycleReadRuntime>()', 'server runtime reuse'],
  [serverComposition, 'host.with_shared_value(runtime)', 'host attachment'],
  [commerceCargo, 'tokio.workspace = true', 'task-local dependency'],
]) requireText(source, value, label);
forbidText(
  fulfillmentCallContext,
  'request.channel_slug.clone()',
  'un-normalized fulfillment request channel',
);

for (const [source, value, label] of [
  [fulfillmentLookupQuery, 'current_tenant_scope(ctx, Some(tenant_id), "Fulfillment reads")?', 'fulfillment lookup tenant binding'],
  [fulfillmentLookupQuery, 'let tenant_id =', 'fulfillment lookup validated tenant local binding'],
  [fulfillmentListQuery, 'current_tenant_scope(ctx, Some(tenant_id), "Fulfillment reads")?', 'fulfillment list tenant binding'],
  [fulfillmentListQuery, 'let tenant_id =', 'fulfillment list validated tenant local binding'],
  [orderQuery, 'current_tenant_scope(ctx, Some(tenant_id), "Order fulfillment reads")?', 'order fulfillment tenant binding'],
  [orderQuery, 'let fulfillment_tenant_id =', 'order fulfillment validated tenant local binding'],
]) requireText(source, value, label);

forbidText(orderQuery, '.find_by_order(tenant_id,', 'mounted latest fulfillment read must use validated tenant');

for (const [value, label] of [
  ['FulfillmentService', 'facade import'],
  ['.get_fulfillment(tenant_id, id)', 'query lookup facade call'],
  ['.list_fulfillments(', 'query list facade call'],
  ['.find_by_order(fulfillment_tenant_id, id)', 'query latest facade call'],
  ['Err(rustok_fulfillment::error::FulfillmentError::FulfillmentNotFound(_))', 'optional lookup none'],
  ['Err(err) => return Err(async_graphql::Error::new(err.to_string()))', 'typed source bridge'],
]) requireText(query, value, label);
forbidText(query, '::rustok_fulfillment::FulfillmentService', 'query concrete service path');

if ((facade.match(/::rustok_fulfillment::FulfillmentService::new\(db\)/g) ?? []).length !== 0) {
  failures.push('facade must not construct concrete fulfillment service');
}
if ((graphqlRuntime.match(/in_process_fulfillment_read_port\(db\)/g) ?? []).length !== 1) {
  failures.push('expected one standalone lifecycle factory');
}

for (const [source, value, label] of [
  [lifecycleContract, 'pub trait FulfillmentReadPort: Send + Sync {', 'owner lifecycle port'],
  [lifecycleOwner, 'async fn read_fulfillment_projection(', 'owner lookup'],
  [lifecycleOwner, 'async fn list_fulfillment_projections(', 'owner list'],
  [lifecycleOwner, 'async fn find_latest_fulfillment_by_order_projection(', 'owner latest'],
  [lifecycleOwner, 'context.require_policy(PortCallPolicy::read())?', 'owner read policy'],
  [lifecycleOwner, 'PortError::new(kind, code, message, retryable)', 'owner stable error'],
]) requireText(source, value, label);

if (failures.length > 0) {
  console.error('Commerce GraphQL query fulfillment context verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '✔ mounted Commerce GraphQL fulfillment lifecycle reads retain host-scoped owner ports, normalized public channel context, typed failures, bounded diagnostics, optional not-found, and two-second policy',
);
