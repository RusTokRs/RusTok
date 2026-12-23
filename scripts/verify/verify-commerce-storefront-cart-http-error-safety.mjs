#!/usr/bin/env node

import { readFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

import { forbidRawContextLogging } from "./lib/bounded-diagnostics.mjs";

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL("../../", import.meta.url);
const read = (relativePath) =>
  readFileSync(new URL(relativePath, root), "utf8");

const controller = read(
  "crates/modules/rustok-commerce/src/controllers/store/carts.rs",
);
const runtime = read("crates/modules/rustok-commerce/src/controllers/mod.rs");
const cartContext = read(
  "crates/modules/rustok-commerce/src/controllers/store/carts/shipping_owner_reads.rs",
);
const quoteAdapter = read(
  "crates/modules/rustok-commerce/src/storefront_checkout_pricing.rs",
);
const apiPorts = read("crates/libs/rustok-api/src/ports.rs");
const webErrors = read("crates/libs/rustok-web/src/lib.rs");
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
    return "";
  }
  return content.slice(startIndex, endIndex);
};

const mapper = between(
  controller,
  "fn map_cart_port_error(",
  "/// Create a storefront cart",
  "storefront cart port mapper",
);
const createHandler = between(
  controller,
  "pub async fn create_cart(",
  "/// Get storefront cart",
  "create cart handler",
);
const updateLineHandler = between(
  controller,
  "pub async fn update_cart_line_item(",
  "/// Remove storefront cart line item",
  "update line item handler",
);
const routeEntry = between(
  controller,
  "fn log_storefront_cart_route_entry(",
  "fn map_cart_port_error(",
  "storefront cart route entry diagnostics",
);

for (const [value, label] of [
  [
    "OptionalAuthContext, PortError, RequestContext, TenantContext",
    "typed port error import",
  ],
  ["port_error_to_http_error", "shared port HTTP mapper import"],
  ["mod shipping_owner_reads;", "mounted shipping owner read helper"],
  ["fn log_storefront_cart_route_entry(", "bounded route-entry diagnostics"],
  ["fn map_cart_port_error(", "cart port mapper"],
  ['owner = "rustok_cart"', "cart owner logging"],
  ["operation,", "operation logging"],
  ["owner_error_kind,", "typed error-kind logging"],
  ["retryable,", "retryability logging"],
  ["public_status = %public.status", "status logging"],
  ['boundary = "commerce_storefront_cart_http"', "cart HTTP boundary logging"],
]) {
  requireText(controller, value, label);
}

const mountedRuntime = between(runtime, "fn from_host(", "pub fn axum_router(", "mounted Commerce");
for (const marker of ["shared_get::<std::sync::Arc<dyn CartStorefrontPort>>()",
  '"CartStorefrontPort",', "cart_storefront_port,"]) {
  requireText(mountedRuntime, marker, "required host-selected Cart provider");
}
for (const source of [controller, cartContext, mountedRuntime]) {
  forbidText(source, "in_process_cart_storefront_port(", "no mounted REST Cart fallback");
}
for (const operation of ["create_cart", "get_cart", "update_cart_context",
  "add_cart_line_item", "update_cart_line_item", "remove_cart_line_item"]) {
  const start = controller.indexOf(`pub async fn ${operation}(`);
  const end = controller.indexOf("\n///", start);
  const body = controller.slice(start, end < 0 ? undefined : end);
  requireText(body.replace(/runtime\s*\.\s*cart_storefront_port\(\)/gu, "runtime.cart_storefront_port()"), "runtime.cart_storefront_port()", `${operation} uses the selected Cart provider`);
  if (operation === "update_cart_context") {
    requireText(body, "storefront_port.as_ref(),", "pass the reader's Cart port into the context write");
  }
}
requireText(cartContext, "storefront_port: &dyn CartStorefrontPort,", "context write takes the selected owner");
requireText(cartContext, "let updated_cart = storefront_port", "context write uses the supplied owner");

// The mapper consumes the error into the shared safe HTTP envelope, then classifies by the public
// status: transport and invariant failures are technical, everything else is a rejected request.
for (const [value, label] of [
  ['let public = port_error_to_http_error(error);', 'shared safe mapping'],
  ['let critical = matches!(', 'severity selection from the public status'],
  ['StatusCode::SERVICE_UNAVAILABLE', 'unavailable severity input'],
  ['if critical {', 'technical severity branch'],
  ['tracing::error!(', 'technical severity'],
  ['tracing::warn!(', 'ordinary severity'],
  ['tenant_non_nil = !tenant_id.is_nil()', 'tenant identity shape'],
  ['cart_id_present = cart_id.is_some()', 'cart identity presence'],
  ['owner_code_length,', 'owner code shape'],
  ['"storefront cart port operation failed with bounded diagnostics"', 'technical event'],
  ['"storefront cart port operation was rejected with bounded diagnostics"', 'ordinary event'],
  ['public\n}', 'mapped error return'],
]) {
  requireText(mapper, value, label);
}

// Route entry diagnostics name the operation and the identity shapes only.
for (const [value, label] of [
  ['boundary = "commerce_storefront_cart_http"', 'route boundary'],
  ['tenant_non_nil = !tenant_id.is_nil()', 'route tenant shape'],
  ['cart_id_non_nil = cart_id.is_some_and(|value| !value.is_nil())', 'route cart shape'],
  ['line_item_id_non_nil = line_item_id.is_some_and(|value| !value.is_nil())', 'route line-item shape'],
  ['"storefront cart route entered with bounded diagnostics"', 'route entry event'],
]) {
  requireText(routeEntry, value, label);
}

forbidRawContextLogging(failures, controller, "storefront cart controller");

for (const value of [
  "commerce_operation_failed",
  "error.message",
  "err.to_string()",
  "error.to_string()",
  "map_err(rustok_web::port_error_to_http_error)",
  "port_error_to_http_error(error.clone())",
]) {
  forbidText(controller, value, "unsafe storefront cart public conversion");
}

for (const [pattern, expected, label] of [
  [
    /log_storefront_cart_route_entry\(/g,
    7,
    "route entry helper definition/use count",
  ],
  [/tracing::warn!\(/g, 1, "ordinary severity count"],
  [/tracing::error!\(/g, 1, "technical severity count"],
]) {
  const count = controller.match(pattern)?.length ?? 0;
  if (count !== expected)
    failures.push(`${label}: expected ${expected}, found ${count}`);
}

for (const [value, label] of [
  ['"commerce_store_cart_context_invalid"', "cart-context validation code"],
  [
    '"Currency code is required unless it can be resolved from region or country"',
    "static currency message",
  ],
  ["super::resolve_context_with_region(", "store context resolution"],
  ["currency_code", "resolved currency preference"],
  ["CartStorefrontCreateRequest {", "typed create request"],
  ["customer_id,", "customer identity propagation"],
  [
    "region_id: context.region.as_ref().map(|region| region.id)",
    "resolved region propagation",
  ],
  ["locale_code: Some(context.locale.clone())", "resolved locale propagation"],
  ["channel_id: request_context.channel_id", "channel ID propagation"],
  [
    "channel_slug: request_context.channel_slug.clone()",
    "channel slug propagation",
  ],
  ["StatusCode::CREATED", "created response status"],
]) {
  requireText(createHandler, value, label);
}

for (const operation of [
  '"create_cart"',
  '"get_cart"',
  '"update_cart_context_read"',
  '"add_cart_line_item"',
  '"update_cart_line_item_read"',
  '"update_cart_line_item"',
  '"remove_cart_line_item_read"',
  '"remove_cart_line_item"',
]) {
  requireText(controller, operation, "cart diagnostic operation label");
}

const mapperUses = controller.match(/map_cart_port_error\(/g) ?? [];
if (mapperUses.length !== 11) {
  failures.push(
    `expected mapper definition plus ten Cart/workflow callsites, found ${mapperUses.length}`,
  );
}
const directSharedMapperUses =
  controller.match(/\.map_err\(port_error_to_http_error\)\?/g) ?? [];
if (directSharedMapperUses.length !== 1) {
  failures.push(
    `expected exactly one direct shared mapper use for the pricing owner, found ${directSharedMapperUses.length}`,
  );
}

for (const [value, label] of [
  ["pub async fn create_cart(", "create handler"],
  ["pub async fn get_cart(", "get handler"],
  ["pub async fn update_cart_context(", "context update handler"],
  ["pub async fn add_cart_line_item(", "add line handler"],
  ["pub async fn update_cart_line_item(", "update line handler"],
  ["pub async fn remove_cart_line_item(", "remove line handler"],
  ["ensure_storefront_channel_enabled(", "channel guard"],
  ["current_customer_id(", "customer lookup"],
  ["ensure_store_cart_access(", "cart ownership guard"],
  [
    "runtime.shipping_option_read_port()",
    "host-selected Fulfillment shipping read port",
  ],
  ["shipping_owner_reads::prepare_line_mutation_shipping_response(", "cart shipping enrichment"],
  [
    "shipping_owner_reads::apply_cart_context_patch(",
    "cart context shipping validation",
  ],
  ["storefront_cart_port_context(", "cart port context"],
]) {
  requireText(controller, value, label);
}

for (const value of [
  "super::enrich_storefront_cart_for_db(",
  "super::apply_cart_context_patch_for_db(",
  "FulfillmentService::new(",
]) {
  forbidText(
    controller,
    value,
    "stale mounted storefront shipping construction",
  );
}

for (const [value, label] of [
  ["CartStorefrontReadRequest { cart_id: id }", "typed cart read"],
  [
    "crate::storefront_cart_runtime::StorefrontCartRuntime::new(",
    "shared add workflow",
  ],
  [
    "runtime.inventory_availability_port()?",
    "explicit Inventory owner",
  ],
  [
    "runtime.product_catalog_read_port()?",
    "selected Product projection",
  ],
  ["runtime.pricing_read_port()?", "selected Pricing owner"],
  [
    "crate::storefront_cart_runtime::StorefrontCartAddCommand {",
    "typed add command",
  ],
  ["CartStorefrontRemoveLineItemRequest {", "typed remove-line request"],
]) {
  requireText(controller, value, label);
}

for (const [value, label] of [
  ["workflow", "shared quantity orchestration"],
  [".commit_line_item_quantity(", "authoritative quoted quantity path"],
  ["customer_id,", "admitted customer"],
  ["existing,", "original saved Cart observation"],
  ["input.quantity", "requested quantity"],
  ["map_cart_port_error(error,", "typed shared failure mapping"],
])
  requireText(updateLineHandler, value, label);
forbidText(
  updateLineHandler,
  "update_storefront_line_item_quantity",
  "no unquoted fallback",
);

for (const [value, label] of [
  ["product_id: line.product_id", "original parent identity"],
  [
    "line.variant_id.filter(|id| !id.is_nil())",
    "original non-nil SKU identity",
  ],
  ["channel_id: cart.channel_id", "saved Cart channel ID"],
  ["context.channel = cart.channel_slug.clone()", "no page-channel borrowing"],
  ["quantity: Some(quantity)", "requested line quantity"],
  [
    "cart_quote_matches(&request, &quote)",
    "owner response correlation before price writes",
  ],
])
  requireText(quoteAdapter, value, label);
forbidText(
  updateLineHandler,
  "build_store_pricing_context(",
  "retired duplicate page-fallback builder",
);

for (const [content, value, label] of [
  [apiPorts, "pub struct PortError {", "owner port error type"],
  [apiPorts, "pub kind: PortErrorKind", "owner port kind"],
  [apiPorts, "pub code: String", "owner port code"],
  [apiPorts, "pub message: String", "owner port message"],
  [apiPorts, "pub retryable: bool", "owner port retryability"],
  [
    webErrors,
    "pub fn port_error_to_http_error(error: PortError)",
    "shared port HTTP mapper",
  ],
  [
    webErrors,
    "PortErrorKind::Validation => StatusCode::BAD_REQUEST",
    "validation status",
  ],
  [
    webErrors,
    "PortErrorKind::NotFound => StatusCode::NOT_FOUND",
    "not-found status",
  ],
  [
    webErrors,
    "PortErrorKind::Conflict => StatusCode::CONFLICT",
    "conflict status",
  ],
  [
    webErrors,
    "PortErrorKind::Forbidden => StatusCode::FORBIDDEN",
    "forbidden status",
  ],
  [
    webErrors,
    "PortErrorKind::Unavailable => StatusCode::SERVICE_UNAVAILABLE",
    "unavailable status",
  ],
  [
    webErrors,
    "PortErrorKind::Timeout => StatusCode::GATEWAY_TIMEOUT",
    "timeout status",
  ],
  [
    webErrors,
    "PortErrorKind::InvariantViolation => StatusCode::INTERNAL_SERVER_ERROR",
    "invariant status",
  ],
  [
    webErrors,
    '"The requested service is temporarily unavailable"',
    "safe unavailable message",
  ],
  [
    webErrors,
    '"The requested operation could not be completed"',
    "safe invariant message",
  ],
]) {
  requireText(content, value, label);
}

if (failures.length > 0) {
  console.error(
    "Commerce storefront cart HTTP error-safety verification failed:",
  );
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "✔ Storefront cart handlers use typed safe public envelopes, host-selected shipping reads, and diagnostics",
);
