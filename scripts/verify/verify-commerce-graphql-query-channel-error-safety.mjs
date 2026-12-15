#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');
const commerce = 'crates/modules/rustok-commerce/src/graphql/';
const query = read(`${commerce}query.rs`);
const safeSource = read(`${commerce}safe_query/source.rs`);
const safeQuery = read(`${commerce}safe_query.rs`);
const pricingShim = read(`${commerce}safe_query/source/rustok_pricing_shim.rs`);
const boundary = read(`${commerce}safe_query/query_error_boundary.rs`);
const channel = read('crates/modules/rustok-channel/src/ports.rs');
const failures = [];

function between(source, start, end) {
  const startIndex = source.indexOf(start);
  const endIndex = source.indexOf(end, startIndex + start.length);
  if (startIndex >= 0 && endIndex > startIndex) return source.slice(startIndex, endIndex);
  failures.push(`Unable to isolate ${start}`);
  return '';
}

function requires(source, markers, label) {
  for (const marker of markers) {
    if (!source.includes(marker)) failures.push(`${label}: missing ${marker}`);
  }
}

function forbids(source, pattern, label) {
  if (pattern.test(source)) failures.push(`${label}: forbidden ${pattern}`);
}

const resolver = between(query, 'async fn storefront_pricing_channels(', 'async fn storefront_active_price_lists(');
const mapper = between(boundary, 'fn pricing_channel_options_port_error(', 'pub(crate) struct ShippingOptionGraphqlMessage');
const owner = between(channel, 'impl ChannelPublicOptionsReadPort for crate::ChannelService', '/// Transport-neutral owner boundary');

requires(resolver, [
  'require_module_enabled(ctx, MODULE_SLUG).await?',
  'tenant_id.is_some_and(|id| id != tenant.id)',
  'request.tenant_id != tenant.id',
  'super::require_pricing_storefront_channel_enabled(ctx).await?',
  'inputs.shared_get::<std::sync::Arc<dyn ChannelPublicOptionsReadPort>>()',
  'PortActor::service(MODULE_SLUG)',
  '.with_claim(CHANNEL_PUBLIC_OPTIONS_READ_CLAIM)',
  'timeout(deadline, provider.list_active_channel_options(context))',
  '.map_err(|error| map_error(error.kind))?',
  'Ok(channels.into_iter().map(Into::into).collect())',
], 'Pricing directory resolver');
const readMarker = 'provider.list_active_channel_options(context)';
if (resolver.split(readMarker).length !== 2 ||
    resolver.indexOf('request.tenant_id != tenant.id') > resolver.indexOf(readMarker) ||
    resolver.indexOf('require_pricing_storefront_channel_enabled(ctx).await?') > resolver.indexOf(readMarker)) {
  failures.push('Pricing directory must read the selected provider once after tenant and channel admission');
}

forbids(resolver, /ChannelService|DatabaseConnection|in_process_public_options_read_port|\.list_channel_options\(/, 'Pricing directory owner bypass');
forbids(safeSource, /rustok_channel_shim/, 'Retired Channel query shim');
requires(safeSource, ['include!("../query.rs");'], 'Mounted Commerce query');
requires(owner, ['self.list_channel_options(tenant_id, false)', 'project_channel_error'], 'Channel directory adapter');
requires(mapper, [
  'kind: PortErrorKind',
  '"CHANNEL_REQUEST_INVALID"',
  '"CHANNEL_RESOURCE_NOT_FOUND"',
  '"CHANNEL_CONCURRENT_CONFLICT"',
  '"CHANNEL_TEMPORARILY_UNAVAILABLE"',
  '"CHANNEL_OPERATION_FAILED"',
  'BoundaryError::public(message, code, retryable)',
], 'Static Channel directory error envelope');
forbids(mapper, /ChannelError|error\.(message|code|metadata|to_string)/, 'Provider detail exposure');

const mountedGate = between(
  safeQuery,
  'async fn require_pricing_storefront_channel_enabled(',
  'async fn require_storefront_cart_enabled(',
);
requires(mountedGate, [
  'data_opt::<::rustok_api::graphql::GraphqlRuntimeInputs>()',
  'require_catalog_channel_enabled(ctx).await',
  'else {',
  'require_storefront_channel_enabled(ctx).await',
], 'Mounted Pricing channel admission');
const pricingFactory = between(
  pricingShim,
  'fn in_process_pricing_read_port(',
  '#[::async_trait::async_trait]',
);
requires(pricingFactory, [
  'Some(inputs) =>',
  '.with_channel_selection(inputs.shared_get::<Arc<dyn ActiveChannelSelectionPort>>())',
  'None => ::rustok_pricing::in_process_pricing_read_port(db, event_bus, product_runtime)',
], 'Hosted Pricing channel selection');
forbids(pricingFactory, /unwrap_or|or_else/, 'Hosted Pricing embedded fallback');

for (const [resolverName, end] of [
  ['storefront_active_price_lists', 'storefront_pricing_catalog'],
  ['storefront_pricing_catalog', 'storefront_pricing_product'],
  ['storefront_pricing_product', 'storefront_'],
]) {
  const body = between(query, `async fn ${resolverName}(`, `async fn ${end}`);
  requires(body, [
    'super::require_pricing_storefront_channel_enabled(ctx).await?',
    'ctx.data_opt::<GraphqlRuntimeInputs>(),',
  ], resolverName);
  forbids(body, /require_storefront_channel_enabled\(/, resolverName);
}

if (failures.length > 0) {
  console.error('Commerce GraphQL channel error-safety verification failed:');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log('Commerce GraphQL Pricing reads the selected Channel port after admission and redacts provider errors');
