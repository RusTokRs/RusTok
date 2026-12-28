#!/usr/bin/env node

import { readOwnerPortSource } from "./lib/order-payment-port-source.mjs";
import { readFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL("../../", import.meta.url);
const readDirect = (relativePath) =>
  readFileSync(new URL(relativePath, root), "utf8");
const read = (file) => readOwnerPortSource(readDirect, file);

const owner = read("crates/modules/rustok-order/src/order_read.rs");
const exports = read("crates/modules/rustok-order/src/lib.rs");
const graphqlRuntime = read(
  "crates/modules/rustok-commerce/src/graphql_runtime.rs",
);
const graphqlOrderQuery = read(
  "crates/modules/rustok-commerce/src/graphql/query.rs",
);
const httpRuntime = read(
  "crates/modules/rustok-commerce/src/controllers/mod.rs",
);
const adminRouter = read(
  "crates/modules/rustok-commerce/src/controllers/admin/mod.rs",
);
const adminOrders = read(
  "crates/modules/rustok-commerce/src/controllers/admin/orders_owner_ports.rs",
);
const adminPostOrderReads = read(
  "crates/modules/rustok-commerce/src/controllers/admin/post_order_reads.rs",
);
const adminReturns = read(
  "crates/modules/rustok-commerce/src/controllers/admin/returns.rs",
);
const adminChanges = read(
  "crates/modules/rustok-commerce/src/controllers/admin/changes.rs",
);
const storefrontOrders = read(
  "crates/modules/rustok-commerce/src/controllers/store/orders.rs",
);
const serverRuntime = read(
  "apps/server/src/services/commerce_provider_runtime.rs",
);
const evidence = JSON.parse(
  read(
    "crates/modules/rustok-order/contracts/evidence/order-read-port-source.json",
  ),
);
const note = read("crates/modules/rustok-order/docs/order-read-port.md");
const orderPlan = read(
  "crates/modules/rustok-order/docs/implementation-plan.md",
);
const commercePlan = read(
  "crates/modules/rustok-commerce/docs/implementation-plan.md",
);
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
    return "";
  }
  return source.slice(startIndex, endIndex);
};

for (const [source, value, label] of [
  [owner, "pub trait OrderReadPort: Send + Sync {", "owner read trait"],
  [owner, "async fn read_order_projection(", "order detail operation"],
  [
    owner,
    "async fn read_order_line_inventory_bindings(",
    "saved inventory binding batch operation",
  ],
  [owner, "async fn list_order_projections(", "order list operation"],
  [owner, "async fn read_order_return_projection(", "return detail operation"],
  [owner, "async fn list_order_return_projections(", "return list operation"],
  [owner, "async fn read_order_change_projection(", "change detail operation"],
  [owner, "async fn list_order_change_projections(", "change list operation"],
  [owner, "pub struct ReadOrderProjectionRequest {", "order detail request"],
  [owner, "pub struct ListOrderProjectionsRequest {", "order list request"],
  [
    owner,
    "pub struct ReadOrderReturnProjectionRequest {",
    "return detail request",
  ],
  [
    owner,
    "pub struct ListOrderReturnProjectionsRequest {",
    "return list request",
  ],
  [
    owner,
    "pub struct ReadOrderChangeProjectionRequest {",
    "change detail request",
  ],
  [
    owner,
    "pub struct ListOrderChangeProjectionsRequest {",
    "change list request",
  ],
  [owner, "pub struct OrderProjectionPage {", "order page"],
  [owner, "pub struct OrderReturnProjectionPage {", "return page"],
  [owner, "pub struct OrderChangeProjectionPage {", "change page"],
  [owner, "pub struct InProcessOrderReadPort {", "in-process adapter"],
  [owner, "pub fn in_process_order_read_port(", "root factory"],
  [owner, "context.require_policy(PortCallPolicy::read())?", "read policy"],
  [owner, "Uuid::parse_str(&context.tenant_id)", "tenant parsing"],
  [owner, ".get_order_with_locale_fallback(", "order detail delegation"],
  [owner, ".list_orders_with_locale_fallback(", "order list delegation"],
  [
    owner,
    ".get_return(tenant_id, request.return_id)",
    "return detail delegation",
  ],
  [owner, ".list_returns(", "return list delegation"],
  [
    owner,
    ".get_order_change(tenant_id, request.change_id)",
    "change detail delegation",
  ],
  [owner, ".list_order_changes(", "change list delegation"],
  [owner, "OrderError::Validation(_)", "validation mapping"],
  [owner, "OrderError::OrderNotFound(_)", "order not-found mapping"],
  [owner, "OrderError::OrderReturnNotFound(_)", "return not-found mapping"],
  [owner, "OrderError::OrderChangeNotFound(_)", "change not-found mapping"],
  [owner, "OrderError::Database(_)", "database mapping"],
  [owner, "OrderError::Core(_)", "core mapping"],
  [
    owner,
    "PortError::new(kind, code, message, retryable)",
    "stable port error",
  ],
  [exports, "ListOrderReturnProjectionsRequest", "return contract export"],
  [exports, "ListOrderChangeProjectionsRequest", "change contract export"],
  [
    graphqlRuntime,
    "pub struct CommerceOrderReadRuntime {",
    "Commerce order runtime",
  ],
  [graphqlRuntime, "order_reads: Option<Arc<dyn OrderReadPort>>", "runtime owner port"],
  [
    graphqlRuntime,
    "runtime.order_read_runtime()",
    "GraphQL direct mounted runtime",
  ],
  [graphqlOrderQuery, ".data_opt::<AuthContext>()", "GraphQL actor source"],
  [
    graphqlOrderQuery,
    "ctx.data_opt::<RequestContext>()",
    "GraphQL request source",
  ],
  [graphqlOrderQuery, "request.locale.as_str()", "GraphQL resolved locale source"],
  [
    graphqlOrderQuery,
    "order_read_runtime_from_context(",
    "GraphQL runtime lookup",
  ],
  [
    graphqlOrderQuery,
    ".read_order_projection(",
    "GraphQL order detail port call",
  ],
  [
    graphqlOrderQuery,
    ".list_order_projections(",
    "GraphQL order list port call",
  ],
  [
    graphqlOrderQuery,
    ".read_order_return_projection(",
    "GraphQL return detail port call",
  ],
  [
    graphqlOrderQuery,
    ".list_order_return_projections(",
    "GraphQL return list port call",
  ],
  [
    graphqlOrderQuery,
    ".read_order_change_projection(",
    "GraphQL change detail port call",
  ],
  [
    graphqlOrderQuery,
    ".list_order_change_projections(",
    "GraphQL change list port call",
  ],
  [
    graphqlOrderQuery,
    "Err(error) if error.kind == rustok_api::PortErrorKind::NotFound => return Ok(None)",
    "GraphQL typed detail absence",
  ],
  [
    graphqlOrderQuery,
    "validate_order_change_projection_response(tenant_id, &request, &item)",
    "GraphQL exact change identity proof",
  ],
  [httpRuntime, "fn order_read_port(&self)", "HTTP port getter"],
  [
    serverRuntime,
    "rustok_order::in_process_order_read_port_with_runtime(",
    "server composition using selected native Order participant",
  ],
  [adminOrders, ".list_order_projections(", "admin order list port call"],
  [adminOrders, ".read_order_projection(", "admin order detail port call"],
  [adminRouter, "pub mod post_order_reads;", "admin post-order read module"],
  [
    adminRouter,
    "axum::routing::get(post_order_reads::list_order_returns)",
    "admin return list route",
  ],
  [
    adminRouter,
    "axum::routing::get(post_order_reads::show_order_return)",
    "admin return detail route",
  ],
  [
    adminRouter,
    "axum::routing::get(post_order_reads::list_order_changes)",
    "admin change list route",
  ],
  [
    adminRouter,
    "axum::routing::get(post_order_reads::show_order_change)",
    "admin change detail route",
  ],
  [
    adminPostOrderReads,
    ".list_order_return_projections(",
    "admin return list port call",
  ],
  [
    adminPostOrderReads,
    ".read_order_return_projection(",
    "admin return detail port call",
  ],
  [
    adminPostOrderReads,
    ".list_order_change_projections(",
    "admin change list port call",
  ],
  [
    adminPostOrderReads,
    ".read_order_change_projection(",
    "admin change detail port call",
  ],
  [
    adminPostOrderReads,
    "&[Permission::ORDERS_READ]",
    "admin preserved read permission",
  ],
  [
    adminPostOrderReads,
    "per_page: pagination.limit()",
    "admin clamped page size",
  ],
  [storefrontOrders, ".read_order_projection(", "storefront detail port call"],
  [
    storefrontOrders,
    ".list_order_return_projections(",
    "storefront return port call",
  ],
  [
    storefrontOrders,
    ".list_order_change_projections(",
    "storefront change port call",
  ],
  [
    note,
    "all mounted complete/post-order reads cut over, unvalidated",
    "owner note status",
  ],
  [
    orderPlan,
    "GraphQL return/order-change detail and list reads",
    "order plan checkpoint",
  ],
  [
    commercePlan,
    "GraphQL return/order-change detail and list reads",
    "commerce plan checkpoint",
  ],
])
  requireText(source, value, label);

for (const [value, label] of [
  ["error.message", "owner message control flow"],
  ["error.to_string()", "owner error string control flow"],
  ['format!("{error}")', "formatted owner error control flow"],
  ["PortError::new(kind, code, error", "raw owner error publication"],
])
  forbidText(owner, value, label);
for (const [value, label] of [
  ["fn concrete_owner_service(&self)", "GraphQL concrete service factory"],
  ["::rustok_order::OrderService::new", "GraphQL concrete owner construction"],
  [".get_return(tenant_id, return_id)", "GraphQL concrete return detail"],
  [".list_returns(tenant_id, input)", "GraphQL concrete return list"],
  [".get_order_change(tenant_id, change_id)", "GraphQL concrete change detail"],
  [".list_order_changes(tenant_id, input)", "GraphQL concrete change list"],
])
  forbidText(graphqlOrderQuery, value, label);
for (const [value, label] of [
  ["OrderService::new", "mounted admin concrete owner construction"],
  [".get_return(", "mounted admin concrete return detail"],
  [".list_returns(", "mounted admin concrete return list"],
  [".get_order_change(", "mounted admin concrete change detail"],
  [".list_order_changes(", "mounted admin concrete change list"],
  ["PermissionExtractor", "mounted admin changed permission contract"],
])
  forbidText(adminPostOrderReads, value, label);

const adminList = between(
  adminOrders,
  "pub async fn list_orders(",
  '#[utoipa::path(\n    get,\n    path = "/admin/orders/{id}"',
  "admin list route",
);
const adminDetail = between(
  adminOrders,
  "pub async fn show_order(",
  '#[utoipa::path(\n    post,\n    path = \"/admin/orders/{id}/mark-paid\"',
  "admin detail route",
);
const storefrontOwnership = between(
  storefrontOrders,
  "async fn ensure_customer_owns_order(",
  "/// Get current storefront customer",
  "storefront ownership helper",
);
const storefrontDetail = between(
  storefrontOrders,
  "pub async fn get_order(",
  "/// Create a return request",
  "storefront detail route",
);
const storefrontReturns = between(
  storefrontOrders,
  "pub async fn list_order_returns(",
  "/// List refunds",
  "storefront return list route",
);
const storefrontChanges = storefrontOrders.slice(
  storefrontOrders.indexOf("pub async fn list_order_changes("),
);

for (const [route, label] of [
  [adminList, "admin list route"],
  [adminDetail, "admin detail route"],
  [storefrontOwnership, "storefront ownership helper"],
  [storefrontDetail, "storefront detail route"],
  [storefrontReturns, "storefront return list route"],
  [storefrontChanges, "storefront change list route"],
]) {
  forbidText(
    route,
    ".get_order_with_locale_fallback(",
    `${label} concrete order detail`,
  );
}
for (const [route, value, label] of [
  [
    storefrontReturns,
    "OrderService::new",
    "storefront return concrete service",
  ],
  [storefrontReturns, ".list_returns(", "storefront concrete return list"],
  [
    storefrontChanges,
    "OrderService::new",
    "storefront change concrete service",
  ],
  [
    storefrontChanges,
    ".list_order_changes(",
    "storefront concrete change list",
  ],
])
  forbidText(route, value, label);

for (const [source, value, label] of [
  [
    adminOrders,
    ".mark_paid(",
    "mark-paid mutation stays on the order admin command port",
  ],
  [
    adminOrders,
    ".ship(",
    "ship mutation stays on the order admin command port",
  ],
  [
    adminOrders,
    ".deliver(",
    "deliver mutation stays on the order admin command port",
  ],
  [
    adminOrders,
    ".cancel(",
    "cancel mutation stays on the order admin command port",
  ],
])
  requireText(source, value, label);

const current = evidence.direct_graphql_read_continuation;
for (const key of ["direct_selected_port", "compatibility_shim_removed", "task_local_order_scope_removed", "explicit_withdrawal_authoritative", "shared_producer_consumer_scope_validation", "typed_port_error_retained"]) {
  if (current?.[key] !== true) failures.push(`direct_graphql_read_continuation.${key} must be true`);
}
if (current?.embedded_fallback_allowed !== false || current?.readiness_promoted !== false)
  failures.push("current GraphQL evidence cannot imply embedded fallback or readiness promotion");
// The earlier source-only checkpoint below is historical; it is not the
// authority for current host selection or current scoped tests.
const operationNames = evidence.operations
  ?.map((operation) => operation.name)
  .join(",");
if (evidence.status !== "mounted_consumer_cutover_unvalidated") {
  failures.push(`evidence status mismatch: ${evidence.status}`);
}
if (
  operationNames !==
  "read_order_projection,list_order_projections,read_order_return_projection,list_order_return_projections,read_order_change_projection,list_order_change_projections,read_order_line_inventory_bindings"
) {
  failures.push(`evidence operation inventory mismatch: ${operationNames}`);
}
if (
  evidence.owner?.port !== "OrderReadPort" ||
  evidence.owner?.adapter !== "InProcessOrderReadPort"
) {
  failures.push("evidence owner boundary mismatch");
}
for (const key of [
  "server_runtime_reuse",
  "in_process_default_composed_once",
  "host_runtime_attachment",
  "commerce_http_required",
  "commerce_graphql_schema_data_required",
  "graphql_resolver_scope_published",
  "graphql_embedded_fallback_retained",
  "graphql_request_context_scope_published",
]) {
  if (evidence.runtime_composition?.[key] !== true) {
    failures.push(`evidence runtime_composition.${key} must be true`);
  }
}
for (const [key, expected] of [
  ["commerce_admin_rest_cutover_completed", true],
  ["commerce_admin_return_and_order_change_reads_cutover_completed", true],
  ["commerce_storefront_detail_and_ownership_cutover_completed", true],
  ["commerce_storefront_return_list_cutover_completed", true],
  ["commerce_storefront_order_change_list_cutover_completed", true],
  ["commerce_graphql_order_list_detail_cutover_completed", true],
  ["commerce_graphql_return_and_order_change_reads_cutover_completed", true],
  ["complete_order_projection_consumer_cutover_completed", true],
  ["graphql_post_order_consumer_cutover_completed", true],
  ["admin_post_order_consumer_cutover_completed", true],
  ["post_order_consumer_cutover_completed", true],
  ["all_mounted_consumer_cutover_completed", true],
  ["all_consumer_cutover_completed", true],
  ["cutover_required", false],
]) {
  if (evidence.consumer_inventory?.[key] !== expected) {
    failures.push(`evidence consumer_inventory.${key} must be ${expected}`);
  }
}
if (
  evidence.context?.graphql_locale_source !==
  "explicit_order_locale_or_resolved_request_context_locale"
) {
  failures.push("GraphQL locale source mismatch");
}
if (
  evidence.context?.admin_actor_source !== "validated_auth_context_user" ||
  evidence.context?.admin_channel_source !==
    "resolved_request_context_channel_slug" ||
  evidence.context?.admin_locale_source !== "resolved_request_context_locale"
) {
  failures.push("admin request context source mismatch");
}
if (
  evidence.errors?.owner_message_control_flow !== false ||
  evidence.errors?.all_current_order_error_variants_mapped !== true ||
  evidence.errors?.admin_public_envelopes_preserved !== true ||
  evidence.errors?.storefront_public_envelopes_preserved !== true ||
  evidence.errors?.graphql_order_error_shapes_preserved !== true
) {
  failures.push("evidence error policy mismatch");
}
if (
  evidence.unchanged_scope?.unmounted_admin_compatibility_handlers !==
  "removed_from_admin_returns_and_changes_source"
) {
  failures.push("unmounted compatibility source must remain explicit");
}
if (evidence.decision?.status_promotion !== false) {
  failures.push("source cutover must not promote status");
}
for (const key of [
  "tests_run",
  "cargo_run",
  "workflow_checks_run",
  "ci_run",
  "runtime_parity_proven",
]) {
  if (evidence.validation?.[key] !== false) {
    failures.push(`evidence validation.${key} must remain false`);
  }
}

for (const key of ["format_run", "verifiers_run"]) {
  if (evidence.validation?.[key] !== true)
    failures.push(
      `evidence validation.${key} must record executed source-only checks`,
    );
}

if (failures.length > 0) {
  console.error("Order read port source verification failed:");
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "✔ OrderReadPort publishes seven typed projections and all mounted admin, GraphQL, and storefront complete/post-order query consumers use the host-selected runtime; execution evidence remains open; superseded admin GET handlers are removed",
);
