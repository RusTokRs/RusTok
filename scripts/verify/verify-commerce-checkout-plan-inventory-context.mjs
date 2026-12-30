#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const source = readFileSync(
  new URL(
    'crates/modules/rustok-commerce/src/services/checkout_plan_builder.rs',
    root,
  ),
  'utf8',
);
const catalog = readFileSync(
  new URL(
    'crates/modules/rustok-commerce/src/services/checkout_catalog.rs',
    root,
  ),
  'utf8',
);
const failures = [];

const requireText = (content, value, label) => {
  if (!content.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (content, value, label) => {
  if (content.includes(value)) failures.push(`${label}: forbidden ${value}`);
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

const buildBlock = between(
  source,
  '    pub async fn build(',
  '    async fn validate_cart_inventory(',
  'checkout plan build block',
);
const inventoryBlock = between(
  source,
  '    async fn validate_cart_inventory(',
  '    async fn validate_delivery_groups(',
  'checkout inventory validation block',
);
const inventoryContextBlock = between(
  source,
  'fn inventory_context(',
  'fn port_context(',
  'inventory context helper',
);
const portContextBlock = between(
  source,
  'fn port_context(',
  'fn checkout_plan_inventory_boundary_error(',
  'shared checkout plan context helper',
);
const inventoryMapper = between(
  source,
  'fn checkout_plan_inventory_boundary_error(',
  'fn boundary_error(',
  'inventory boundary mapper',
);
const genericMapper = between(
  source,
  'fn boundary_error(',
  'fn stage_error',
  'generic checkout boundary mapper',
);

for (const [value, label] of [
  ['PortErrorKind', 'typed port error classification import'],
  [
    'const CHECKOUT_PLAN_INVENTORY_BOUNDARY: &str = "commerce_checkout_plan_inventory";',
    'stable inventory boundary identity',
  ],
  [
    'const INVENTORY_OWNER: &str = "rustok_inventory";',
    'truthful inventory owner',
  ],
  [
    'const INVENTORY_AVAILABILITY_OPERATION: &str = "check_availability";',
    'exact inventory owner operation',
  ],
])
  requireText(source, value, label);

for (const [value, label] of [
  ['let inventory_context =', 'retained inventory context'],
  [
    'inventory_context(tenant_id, actor_id, cart, channel_slug_for_inventory.as_deref())',
    'inventory context construction',
  ],
  ['inventory_context.clone()', 'inventory context delegation clone'],
  ['&inventory_context', 'inventory mapper context input'],
  ['.check_availability(', 'inventory owner call'],
  ['InventoryAvailabilityRequest {', 'inventory request'],
  ['variant_id,', 'variant identity'],
  ['requested_quantity: demand.quantity', 'combined SKU quantity'],
  ['let channel_slug_for_inventory = public_channel_slug.clone();', 'preserved normalized channel source'],
  ['let channel_slug = channel_slug_for_inventory.clone();', 'normalized channel request binding'],
  ['requested_quantity: demand.quantity,\n                            channel_slug,', 'request uses the same bound channel'],
  [
    'checkout_plan_inventory_boundary_error(&inventory_context, error)',
    'context-aware inventory mapper',
  ],
  [
    '"Variant {variant_id} does not have enough available inventory for the cart channel"',
    'insufficient inventory validation',
  ],
  [
    'checkout_plan_product_projection_boundary_error(',
    'retained Product projection boundary',
  ],
  [
    'super::checkout_catalog::validate_variant_line(',
    'shared exact SKU/fulfillment admission',
  ],
  [
    'super::checkout_catalog::validate_inventory_observation(',
    'availability correlation',
  ],
])
  requireText(inventoryBlock, value, label);

for (const [value, label] of [
  ['checked_add(line.quantity)', 'checked aggregate SKU demand'],
  ['ProductStatus::Active', 'Product active validation'],
  [
    'line.shipping_profile_slug.as_deref() != Some(current.as_str())',
    'effective profile snapshot validation',
  ],
])
  requireText(catalog, value, label);

const contextBindings =
  inventoryBlock.match(/let inventory_context\s*=/g) ?? [];
const contextClones =
  inventoryBlock.match(/inventory_context\.clone\(\)/g) ?? [];
const mapperInputs = inventoryBlock.match(/&inventory_context/g) ?? [];
if (
  contextBindings.length !== 1 ||
  contextClones.length !== 1 ||
  mapperInputs.length !== 2
) {
  failures.push(
    `expected one retained inventory context, one clone, and two mapper inputs (owner failure and observation correlation), found ${contextBindings.length}/${contextClones.length}/${mapperInputs.length}`,
  );
}

for (const [value, label] of [
  [
    'port_context(tenant_id, actor_id, cart, channel_slug, "inventory")',
    'inventory correlation boundary selection',
  ],
])
  requireText(inventoryContextBlock, value, label);

for (const [value, label] of [
  ['normalize_locale_tag', 'locale normalization'],
  ['PLATFORM_FALLBACK_LOCALE.to_string()', 'fallback locale'],
  [
    'super::checkout_catalog::checkout_actor(actor_id)',
    'guest-aware checkout delegation',
  ],
  ['format!("checkout:{}:{boundary}", cart.id)', 'cart correlation identity'],
  ['.with_deadline(Duration::from_secs(2))', 'owner deadline'],
  [
    'Some(channel_slug) => context.with_channel(channel_slug)',
    'normalized channel context',
  ],
])
  requireText(portContextBlock, value, label);

for (const [value, label] of [
  ['context: &PortContext', 'retained context input'],
  ['error: PortError', 'original port error input'],
  [
    'log_checkout_plan_inventory_boundary_failure(context, &error);',
    'diagnostics before mapping',
  ],
  [
    'boundary_error("check_inventory_availability", error)',
    'unchanged public stage mapping',
  ],
  [
    'fn log_checkout_plan_inventory_boundary_failure(',
    'structured diagnostic helper',
  ],
  ['error = ?error', 'original port error'],
  ['owner = INVENTORY_OWNER', 'truthful owner field'],
  ['correlation_id = %context.correlation_id', 'correlation context'],
  ['tenant_id = %context.tenant_id', 'tenant context'],
  ['actor = ?context.actor', 'actor context'],
  ['channel = ?context.channel', 'channel context'],
  ['locale = %context.locale', 'locale context'],
  ['causation_id = ?context.causation_id', 'causation context'],
  ['traceparent = ?context.traceparent', 'trace context'],
  ['idempotency_key = ?context.idempotency_key', 'idempotency context'],
  ['deadline_ms = ?context.deadline_ms', 'deadline context'],
  [
    'operation = INVENTORY_AVAILABILITY_OPERATION',
    'exact owner operation field',
  ],
  ['stage = "check_inventory_availability"', 'commerce stage field'],
  ['code = %error.code', 'port code'],
  ['internal_message = %error.message', 'public-safe port message'],
  ['error_kind = ?error.kind', 'typed port error kind'],
  ['retryable = error.retryable', 'retryability'],
  ['boundary = CHECKOUT_PLAN_INVENTORY_BOUNDARY', 'boundary field'],
  [
    'PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation',
    'technical severity classification',
  ],
  ['tracing::error!(', 'technical failure severity'],
  ['tracing::warn!(', 'ordinary rejection severity'],
  ['"checkout plan inventory owner boundary failed"', 'technical event'],
  ['"checkout plan inventory owner boundary was rejected"', 'rejection event'],
])
  requireText(inventoryMapper, value, label);

const diagnosticsIndex = inventoryMapper.indexOf(
  'log_checkout_plan_inventory_boundary_failure(context, &error);',
);
const mappingIndex = inventoryMapper.indexOf(
  'boundary_error("check_inventory_availability", error)',
);
if (!(diagnosticsIndex >= 0 && diagnosticsIndex < mappingIndex)) {
  failures.push(
    'inventory diagnostics must run before public boundary mapping',
  );
}

for (const [value, label] of [
  ['CheckoutError::BoundaryFailure {', 'stable public boundary envelope'],
  ['stage,', 'stable stage'],
  ['kind: error.kind', 'stable typed kind'],
  ['code: error.code', 'stable code'],
  ['message: error.message', 'stable message'],
  ['retryable: error.retryable', 'stable retryability'],
])
  requireText(genericMapper, value, label);

for (const [value, label] of [
  ['list_marketplace_line_snapshots(', 'marketplace snapshot remains mounted'],
  [
    'checkout_plan_marketplace_snapshot_boundary_error(',
    'marketplace retained-context mapper remains mounted',
  ],
])
  requireText(buildBlock, value, label);

for (const [value, label] of [
  [
    '.check_availability(\n                    inventory_context(',
    'inline inventory context delegation',
  ],
  [
    '.map_err(|error| boundary_error("check_inventory_availability", error))?',
    'context-dropping inventory mapper',
  ],
  [
    'checkout_plan_inventory_boundary_error(error)',
    'context-free inventory mapper',
  ],
])
  forbidText(inventoryBlock, value, label);

if (failures.length > 0) {
  console.error('Checkout plan inventory context verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '✔ Checkout plan inventory availability retains owner context without changing product, marketplace, validation, or public envelope behavior',
);
