#!/usr/bin/env node

// Source contract only: the owner transaction, request/observation and all live transport
// handoffs. This is not SQL, compilation, remote execution, a receipt or concurrency evidence.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { containsMarker, spaced } from "./lib/source-text.mjs";
import { rustFunctionBody } from "./verify-cart-priced-write-context.mjs";

const repository = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../..",
);
export const sourceFiles = {
  ports: "crates/modules/rustok-cart/ports/src/cart_contracts.rs",
  nativePorts: "crates/modules/rustok-cart/src/ports.rs",
  owner: "crates/modules/rustok-cart/src/owner_ports.rs",
  guarded: "crates/modules/rustok-cart/src/guarded_ports.rs",
  context: "crates/modules/rustok-cart/src/services/cart/context.rs",
  cartService: "crates/modules/rustok-cart/src/services/cart.rs",
  types: "crates/modules/rustok-cart/ports/src/pricing.rs",
  projection: "crates/modules/rustok-cart/ports/src/context_projection.rs",
  pricing: "crates/modules/rustok-cart/src/services/cart/pricing.rs",
  guard: "crates/modules/rustok-cart/src/pricing_context_guard.rs",
  helpers: "crates/modules/rustok-cart/src/services/cart/helpers.rs",
  checkout: "crates/modules/rustok-cart/src/services/cart/checkout.rs",
  snapshot: "crates/modules/rustok-cart/src/checkout_snapshot.rs",
  atomic: "crates/modules/rustok-cart/src/atomic_checkout_port.rs",
  atomicContract: "crates/modules/rustok-cart/ports/src/atomic_checkout.rs",
  lib: "crates/modules/rustok-cart/src/lib.rs",
  planner: "crates/modules/rustok-commerce/src/storefront_checkout_pricing.rs",
  rest: "crates/modules/rustok-commerce/src/controllers/store/carts/shipping_owner_reads.rs",
  patch: "crates/modules/rustok-commerce/src/controllers/store/mod.rs",
  graphql: "crates/modules/rustok-commerce/src/graphql/mutations/cart.rs",
  gqlError:
    "crates/modules/rustok-commerce/src/graphql/mutations/typed_reprice_helper.rs",
  native: "crates/modules/rustok-commerce/src/storefront_checkout_runtime.rs",
  staged: "crates/modules/rustok-commerce/src/services/staged_checkout.rs",
  region: "crates/modules/rustok-commerce/src/services/context.rs",
  evidence:
    "crates/modules/rustok-cart/contracts/evidence/cart-contract-test-static-matrix.json",
};
export const sourcePaths = Object.values(sourceFiles);

export function verifyCartContextPricingAtomicity({ root = repository } = {}) {
  const failures = [];
  const sources = Object.fromEntries(
    Object.entries(sourceFiles).map(([key, file]) => [
      key,
      fs.readFileSync(path.join(root, file), "utf8"),
    ]),
  );
  const require = (source, marker, label) => {
    if (!containsMarker(source, marker))
      failures.push(`${label}: missing ${marker}`);
  };
  const forbid = (source, marker, label) => {
    if (containsMarker(source, marker))
      failures.push(`${label}: forbidden ${marker}`);
  };
  const body = (source, name) => {
    const result = rustFunctionBody(source, name);
    if (!result) failures.push(`missing function ${name}`);
    return result;
  };
  const before = (source, first, second, label) => {
    const text = spaced(source),
      a = text.indexOf(spaced(first)),
      b = text.indexOf(spaced(second));
    if (a < 0 || b < 0 || a >= b)
      failures.push(`${label}: ${first} must precede ${second}`);
  };

  for (const marker of [
    "pub struct CartContextUpdateRequest",
    "pub input: UpdateCartContextInput",
    "pub pricing_context: crate::CartPricingContextGuard",
    "pub pricing: crate::CartContextPricing",
  ])
    require(sources.ports, marker, "one owner context command");
  if (
    (sources.ports.match(/pub struct CartContextUpdateRequest\b/g) ?? [])
      .length !== 1
  )
    failures.push("one context command definition is required");
  for (const retired of [
    "CartStorefrontContextUpdateRequest",
    "CartCheckoutContextUpdateRequest",
  ])
    for (const key of ["ports", "nativePorts", "owner", "guarded", "lib"])
      forbid(sources[key], retired, "no parallel context request aliases");
  for (const type of [
    "CartContextPricing",
    "CartContextPricingPlan",
    "CartPricingScope",
  ])
    require(sources.lib, type, "public owner command dependencies");
  for (const marker of [
    "pub enum CartContextPricing",
    "Preserve",
    "Reprice(CartContextPricingPlan)",
    "pub scope: CartPricingScope",
    "pub updates: Vec<CartLineItemPricingUpdate>",
  ])
    require(sources.types, marker, "explicit complete price plan");

  const update = body(sources.context, "update_context");
  for (const [first, second] of [
    ["normalize_context_input(input)?", "self.db.begin()"],
    ["load_cart_for_update_in_tx(", "ensure_active("],
    ["ensure_active(", "pricing_context.verify_locked("],
    ["pricing_context.verify_locked(", "match pricing"],
    ["plan.scope != target", "apply_pricing_updates("],
    ["apply_pricing_updates(", "let updated = apply_context_input("],
    ["apply_context_input(", "recalculate_totals("],
    ["recalculate_totals(", "self.finish_with_response("],
  ])
    before(update, first, second, "one locked context/price adoption");
  const finish = body(sources.cartService, "finish_with_response");
  before(finish, ".response_on(", "txn.commit()", "localized response before commit");
  require(finish, "txn.rollback().await?", "response failure rollback");
  require(sources.atomicContract, "pub effective_locale_code: Option<String>", "checkout quotes bind effective locale");
  require(sources.planner, "effective_locale_code: pricing_cart.locale_code", "pricing resolver publishes exact normalized locale");
  const checkoutAdoption = body(sources.checkout, "apply_checkout_pricing_plan");
  before(checkoutAdoption, "pricing_plan.effective_locale_code != expected_locale", "for update in pricing_plan.line_items", "locale proof before price effects");
  require(update, "PricingCoverage::Complete", "context repricing is complete, not a supplied subset");
  require(update, "ensure_preserved_price_basis(", "explicit preserve validation");
  for (const foreign of [
    "resolve_product_price(",
    "resolve_product_prices(",
    "check_availability(",
    "ProductCatalogReadPort",
  ])
    forbid(
      update,
      foreign,
      "new Product/Pricing/Inventory IO precedes owner lock",
    );
  const batch = body(sources.pricing, "apply_pricing_updates");
  for (const marker of [
    "PricingCoverage::Complete && updates_map.len() != lines.len()",
    "updates_map.insert(update.line_item_id, update).is_some()",
    "*quantity != update.quantity",
    "CartError::CartLineItemNotFound(update.line_item_id)",
    "update_line_item_marketplace_snapshot_in_tx(",
    "replace_pricing_adjustments(",
  ])
    require(batch, marker, "exact shared price adoption");
  before(
    batch,
    "for update in updates_map.values()",
    "for line in lines",
    "validate all coverage/quantities before any line write",
  );
  const basis = body(sources.types, "same_price_basis");
  for (const field of [
    "currency_code",
    "region_id",
    "channel_id",
    "channel_slug",
    "locale_code",
  ])
    require(basis, `self.${field} == other.${field}`, "preserve unit-price basis");
  forbid(
    basis,
    "self.country_code ==",
    "country belongs to current tax/shipping, not an invented Pricing selector",
  );
  require(body(
    sources.projection,
    "normalize_context_input",
  ), "selection.validate()", "bounded nested input validation");
  const projection = body(sources.projection, "project_context");
  require(projection, "resolve_shipping_selection_patch(", "owner-normalized hypothetical shipping context");
  forbid(
    projection,
    ".update(",
    "projection is not an acknowledgement or write",
  );
  const shipping = body(sources.projection, "resolve_shipping_selection_patch");
  require(shipping, "selected_keys.insert(key.clone())", "reject overlapping resolved groups");
  for (const old of [
    ".or(cart.selected_shipping_option_id)",
    ".or(current_selected_shipping_option_id)",
  ])
    forbid(shipping, old, "explicit scalar None is not old-option fallback");
  require(shipping, "let option_id = input.selected_shipping_option_id;", "scalar replacement remains explicit");

  for (const name of [
    "update_storefront_context",
    "update_cart_checkout_context",
  ]) {
    const admitted = body(sources.guarded, name);
    before(
      admitted,
      "authorize_cart(",
      "bind_authorized_access(",
      `${name} current authorization`,
    );
    require(admitted, "request.pricing_context.bind_authorized_access(&authorized)", `${name} access binding without content rebasing`);
    require(body(
      sources.owner,
      name,
    ), ".update_context(tenant_id, request)", `${name} forwards the whole original command`);
  }
  require(body(
    sources.owner,
    "update_storefront_context",
  ), "CartContextPricing::Reprice", "buyer updates cannot choose Preserve");

  const prepare = body(sources.planner, "prepare_storefront_cart_context_with_selected_pricing");
  before(
    prepare,
    "CartPricingContextGuard::capture(cart)",
    "cart.project_context(",
    "observe original context before target projection",
  );
  for (const marker of [
    "CartStatus::Active",
    "cart_pricing_context(context.clone(), &target)",
    "(line.product_id, line.quantity)",
    "entry(variant_id)",
    "chunks(MAX_PRICE_RESOLUTION_VARIANTS)",
    "pricing.ok_or_else(",
    ".resolve_product_prices(read_context.clone(), request)",
    "batch.items.len() != chunk.len()",
    "chunk.iter().zip(batch.items)",
    "item.variant_id != *expected",
    "parent.is_some_and(|id| item.product_id != id)",
    "item.price.ok_or_else(",
    "cart_quote_matches(&expected_request, &quote)",
    "CartContextPricing::Reprice",
    "CartPricingScope::capture(&target)",
  ])
    require(prepare, marker, "complete selected batch observation");
  require(prepare, "tokio::time::timeout(budget, async", "all batches share one inherited wait budget");
  require(prepare, "context.deadline_ms.unwrap_or(2000)", "caller deadline is retained");
  for (const marker of [
    ".resolve_product_price(",
    "PortContext::new(",
    ".update_storefront_context(",
    ".reprice_storefront_line_items(",
    "CartContextPricing::Preserve",
  ])
    forbid(
      prepare,
      marker,
      "no fallback/provider/Cart write during price preparation",
    );

  for (const [key, name] of [
    ["rest", "apply_cart_context_patch"],
    ["graphql", "update_storefront_cart_context"],
    ["native", "select_storefront_shipping_option"],
    ["native", "create_storefront_payment_collection"],
  ]) {
    const transport = body(sources[key], name);
    before(
      transport,
      key === "native" ? "crate::prepare_storefront_cart_context(" : "prepare_storefront_cart_context_with_selected_pricing(",
      ".update_storefront_context(",
      `${name} observes before its single owner command`,
    );
    if ((transport.match(/\.update_storefront_context\(/g) ?? []).length !== 1)
      failures.push(`${name} must issue one context command`);
    forbid(
      transport,
      "reprice_storefront_cart_line_items(",
      `${name} cannot commit context then reprice`,
    );
    forbid(
      transport,
      "reprice_storefront_cart_line_items_for_db(",
      `${name} cannot commit context then reprice`,
    );
  }
  for (const [key, name] of [
    ["rest", "apply_cart_context_patch"],
    ["graphql", "update_storefront_cart_context"],
    ["native", "select_storefront_shipping_option"],
  ]) {
    before(
      body(sources[key], name),
      "resolve_cart_channel_with_port(",
      ".update_storefront_context(",
      `${name} checks the saved selector through the selected Channel port before writing`,
    );
  }
  for (const [source, name, optionRead, responseMapper] of [
    [sources.rest, "apply_cart_context_patch", "list_cart_shipping_options(", "apply_cart_shipping_options("],
    [sources.graphql, "update_storefront_cart_context", "load_cart_shipping_options(", "enrich_cart_delivery_groups_from_options("],
  ]) {
    const mutation = body(source, name);
    before(mutation, optionRead, ".update_storefront_context(", `${name} obtains response options before writing Cart`);
    before(mutation, ".update_storefront_context(", responseMapper, `${name} projects the committed Cart in memory`);
    forbid(mutation, "enrich_storefront_cart(", `${name} must not perform a second option read after writing`);
  }
  forbid(
    body(sources.rest, "apply_cart_context_patch"),
    "region.countries.first()",
    "requested country/null must not become first regional country",
  );
  require(body(
    sources.patch,
    "requested_cart_context",
  ), "shipping_selections: patch.shipping_selections", "missing group patch is not an invented vector overriding scalar null");
  require(sources.graphql, "cart_context_preparation_error", "established GraphQL refresh envelope");
  require(body(
    sources.gqlError,
    "cart_context_preparation_error",
  ), "public_graphql_error(error.retryable)", "exact retry metadata on preparation failures");

  const staged = body(sources.staged, "complete_checkout");
  before(staged, "CheckoutOperationStatus::Completed.as_str()", ".prepare(", "completed checkout recovery before new atomic Cart preparation");
  require(staged, "self.atomic_cart_checkout", "canonical atomic checkout binding");
  require(body(
    sources.checkout,
    "prepare_checkout_with_pricing",
  ), "ensure_preserved_price_basis(", "planless atomic prepare cannot change unit-price basis");
  const snapshot = body(sources.snapshot, "read_checkout_snapshot");
  require(snapshot, ".and_then(snapshot_from_cart)", "read-only frozen snapshot projection");
  for (const marker of [".begin_checkout(", ".update_context(", ".prepare_checkout("])
    forbid(snapshot, marker, "no mutable snapshot adapter");
  const boundPrepare = body(sources.atomic, "prepare_bound_cart");
  require(boundPrepare, ".prepare_checkout_with_pricing(", "one atomic owner prepare");
  for (const marker of [".begin_checkout(", ".update_context("])
    forbid(boundPrepare, marker, "no split context/lifecycle preparation");
  forbid(body(sources.atomic, "begin_cart_checkout"), "prepare_bound_cart(", "durable handle is sole preparation entry");
  require(body(
    sources.atomic,
    "update_cart_checkout_context",
  ), '"cart.checkout_context_locked"', "frozen materialization is not a context writer");
  require(sources.region, "Country is not part of the requested region", "region/country eligibility");
  const matrix = JSON.parse(sources.evidence);
  for (const name of [
    "update_storefront_context",
    "update_cart_checkout_context",
  ]) {
    const row = matrix.cases.find((item) => item.operation === name);
    if (!row?.assertions?.includes("active_only_atomic_context_price_adoption"))
      failures.push(
        `${name}: static evidence must record atomic context semantics`,
      );
    if (row?.execution_status !== "static_locked_runtime_pending")
      failures.push(`${name}: do not promote unexecuted runtime evidence`);
  }
  return { failures };
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const result = verifyCartContextPricingAtomicity();
  if (result.failures.length) {
    console.error(result.failures.join("\n"));
    process.exitCode = 1;
  } else
    console.log(
      "Cart atomic context/pricing source contract passed: one owner command, original observation, exact bounded batches and frozen recovery; no compilation/runtime/test claim.",
    );
}
