#!/usr/bin/env node
// Selected Product -> Pricing source contracts, not compilation, tests or remote execution.
import { readFileSync, readdirSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

// Reads a single source file, or concatenates a split module directory.
export function readSource(root, relative) {
  const absolute = path.join(root, relative);
  if (statSync(absolute).isDirectory()) {
    return readdirSync(absolute)
      .filter((file) => file.endsWith(".rs"))
      .map((file) => readFileSync(path.join(absolute, file), "utf8"))
      .join("\n");
  }
  return readFileSync(absolute, "utf8");
}

export const sourcePaths = {
  host: "apps/server/src/services/commerce_provider_runtime.rs",
  graphqlRuntime: "crates/modules/rustok-commerce/src/graphql_runtime.rs",
  pricingMutations: "crates/modules/rustok-commerce/src/graphql/mutations/pricing.rs",
  productRuntime: "crates/modules/rustok-product/src/runtime.rs",
  flexSchemaSelection: "apps/server/src/services/field_definition_registry_bootstrap.rs",
  eventHost: "apps/server/src/services/module_event_dispatcher.rs",
  productProjection: "crates/modules/rustok-product/src/services/catalog/projection.rs",
  productQueries: "crates/modules/rustok-product/src/services/catalog/queries.rs",
  identities: "crates/modules/rustok-product/ports/src/variant_identity.rs",
  bindings: "crates/modules/rustok-product/ports/src/pricing_lifecycle.rs",
  identityTypes: "crates/modules/rustok-product/ports/src/types.rs",
  service: "crates/modules/rustok-pricing/src/services/pricing",
  ports: "crates/modules/rustok-pricing/src/ports",
  read: "crates/modules/rustok-pricing/src/integrations/read_context.rs",
  write: "crates/modules/rustok-pricing/src/integrations/write_context.rs",
  publicError: "crates/modules/rustok-pricing/ports/src/error.rs",
  standalone: "crates/modules/rustok-pricing/src/bin/service.rs",
  pricingManifest: "crates/modules/rustok-pricing/Cargo.toml",
  channelOwner: "crates/modules/rustok-channel/src/ports.rs",
  channelNative: "crates/modules/rustok-channel/embedded/src/lib.rs",
  channelNativeManifest: "crates/modules/rustok-channel/embedded/Cargo.toml",
  channelPortsManifest: "crates/modules/rustok-channel/ports/Cargo.toml",
  http: "crates/modules/rustok-commerce/src/controllers/mod.rs",
  restCart: "crates/modules/rustok-commerce/src/controllers/store/carts.rs",
  restReprice: "crates/modules/rustok-commerce/src/controllers/store/mod.rs",
  query: "crates/modules/rustok-commerce/src/graphql/query.rs",
  queryShim:
    "crates/modules/rustok-commerce/src/graphql/safe_query/source/rustok_pricing_shim.rs",
  mutations: "crates/modules/rustok-commerce/src/graphql/mutations/cart.rs",
  cartShim: "crates/modules/rustok-commerce/src/graphql/mutations/safe_cart.rs",
  checkoutRuntime:
    "crates/modules/rustok-commerce/src/storefront_checkout_runtime.rs",
  staged:
    "crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs",
  resolver: "crates/modules/rustok-commerce/src/storefront_checkout_pricing.rs",
  typedReprice:
    "crates/modules/rustok-commerce/src/graphql/mutations/typed_reprice_helper.rs",
  cartErrors:
    "crates/modules/rustok-commerce/src/graphql/mutations/safe_helpers.rs",
  mountedRuntime:
    "crates/modules/rustok-commerce/src/storefront_checkout_runtime_mounted.rs",
  nativeBuyer:
    "crates/modules/rustok-product/storefront/src/transport/native_server_adapter.rs",
  nativeCart:
    "crates/modules/rustok-cart/storefront/src/transport/buyer_native.rs",
  nativeDecrement:
    "crates/modules/rustok-cart/storefront/src/transport/native_server_adapter_ssr.rs",
  nativePricing:
    "crates/modules/rustok-pricing/storefront/src/transport/native_server_adapter.rs",
  nativeAdmin:
    "crates/modules/rustok-pricing/admin/src/transport/native_server_adapter",
  nativeOrder:
    "crates/modules/rustok-order/storefront/src/transport/native_server_adapter/server_functions.rs",
  nativePayment:
    "crates/modules/rustok-payment/storefront/src/transport/native_server_adapter/server_functions.rs",
  nativeShipping:
    "crates/modules/rustok-fulfillment/storefront/src/transport/native_server_adapter/server_functions.rs",
};

const compact = (text) => text.replace(/\s+/g, "").replace(/,(?=\))/g, "");

// Isolate the actual function body, ignoring braces in strings and comments.
function functionBody(source, name) {
  const pattern = new RegExp(`\\bfn\\s+${name}\\s*(?:<[^>]*>)?\\s*\\(`);
  const match = pattern.exec(source);
  if (!match) return "";
  const start = source.indexOf("{", match.index + match[0].length);
  let depth = 0;
  let quoted = false;
  let escaped = false;
  let lineComment = false;
  let blockComment = 0;
  for (let index = start; index >= 0 && index < source.length; index += 1) {
    const character = source[index];
    const next = source[index + 1];
    if (lineComment) {
      if (character === "\n") lineComment = false;
      continue;
    }
    if (blockComment) {
      if (character === "/" && next === "*") {
        blockComment += 1;
        index += 1;
      } else if (character === "*" && next === "/") {
        blockComment -= 1;
        index += 1;
      }
      continue;
    }
    if (quoted) {
      if (escaped) escaped = false;
      else if (character === "\\") escaped = true;
      else if (character === '"') quoted = false;
      continue;
    }
    if (character === "/" && next === "/") {
      lineComment = true;
      index += 1;
      continue;
    }
    if (character === "/" && next === "*") {
      blockComment = 1;
      index += 1;
      continue;
    }
    if (character === '"') {
      quoted = true;
      continue;
    }
    if (character === "{") depth += 1;
    else if (character === "}" && --depth === 0)
      return source.slice(start, index + 1);
  }
  return "";
}

export function verifyPricingProductIdentityContext(sources) {
  const failures = [];
  for (const name of Object.keys(sourcePaths)) {
    if (typeof sources[name] !== "string")
      failures.push(`missing source: ${name}`);
  }
  if (failures.length) return failures;
  const require = (source, marker, label) => {
    if (!compact(source).includes(compact(marker)))
      failures.push(`${label}: missing ${marker}`);
  };
  const forbid = (source, marker, label) => {
    if (source.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
  };
  const before = (source, first, second, label) => {
    const left = source.indexOf(first);
    const right = source.indexOf(second);
    if (left < 0 || right < 0 || left >= right)
      failures.push(`${label}: admission must precede the dependent read`);
  };

  require(sources.standalone,
    ".with_channel_selection(Some(rustok_channel_embedded::in_process_active_selection_port(db)))",
    "standalone Pricing selects only active Channel identity");
  for (const marker of ["rustok_channel::", ".with_channel_runtime(", ".with_channel_reference_read(", ".with_channel_write_reference("]) {
    forbid(sources.standalone, marker, "standalone Pricing must not compose Channel write or full runtime");
  }
  const pricingProduction = sources.pricingManifest.split("[dev-dependencies]")[0];
  forbid(pricingProduction, "dep:rustok-channel\"", "standalone Pricing must not link the Channel runtime");
  if (/^rustok-channel\s*=/m.test(pricingProduction))
    failures.push("standalone Pricing must not link the Channel runtime");
  if (/^rustok-channel\s*=/m.test(sources.channelNativeManifest))
    failures.push("native identity adapter cannot import the Channel runtime");
  forbid(sources.channelPortsManifest, "rustok-channel-embedded", "portable Channel ports cannot import a native adapter");
  require(sources.channelOwner, "pub use rustok_channel_embedded::in_process_active_selection_port", "Channel factory shares native implementation");
  require(sources.channelOwner, "rustok_channel_embedded::resolve_active_selection(&self.db, context, selector)", "legacy Channel trait shares native implementation");
  require(sources.channelNative, "POSTGRES_ACTIVE_CHANNEL_SELECTORS", "native Channel adapter uses owner projection");

  require(sources.productRuntime, "variant_identity_read_port: Option<Arc<dyn ProductVariantIdentityReadPort>>", "explicit Product capability");
  require(functionBody(
    sources.productRuntime,
    "compose_in_process",
  ), ".with_variant_identity_read_port(catalog.clone())", "shared embedded Product owner");
  for (const source of [sources.host, sources.eventHost]) {
    require(source, "let flex_schema = select_product_flex_schema(",
      "Product HTTP/event composition selects the same Flex schema authority");
    forbid(source, "FlexAttachedFieldReadService::new(", "no independent host schema factory");
    require(source, "!runtime.matches_selected_flex_schema(selected)",
      "precomposed Product runtime rejects contradictory explicit Flex selection");
  }
  const selectedFlex = functionBody(sources.flexSchemaSelection, "select_product_flex_schema");
  require(selectedFlex, "registry.is_some_and(|registry| !registry.contains(\"product\"))",
    "Product owner must be selected");
  before(selectedFlex, "local", "build_selected_field_def_registry",
    "explicit Flex selection precedes native composition");
  require(selectedFlex, "server.shared_get::<Option<SelectedProductFlexSchema>>()",
    "explicit Flex withdrawal masks bare reader");
  const schemaCall = functionBody(sources.productProjection, "catalog_flex_schema");
  require(schemaCall, "tokio::time::timeout(deadline, port.read_attached_schema(context.clone(), donor))",
    "bounded Flex schema read");
  require(schemaCall, ".verify_scope(tenant_id, donor)", "exact Flex schema response correlation");
  const storefront = functionBody(sources.productQueries, "get_published_product_by_id_with_locale_fallback_in_context");
  before(storefront, "if visible.as_ref().is_none_or(", ".get_product_for_catalog_read(",
    "storefront visibility check");
  require(storefront, "Some(context) => { self.get_product_for_catalog_read(tenant_id, product_id, locale, Some(fallback_locale), Some(MAX_STOREFRONT_PRODUCT_VARIANTS), context)",
    "public storefront uses selected Flex schema with bounded variants");
  require(functionBody(sources.productRuntime, "in_process_with_flex_schema"),
    "Self::compose_in_process(db, event_bus, pricing_port, inventory_port, taxonomy_port, CatalogFlexSchemaRead::Selected(flex_schema))",
    "selected Flex composition preserves common Product owner");
  require(functionBody(
    sources.productRuntime,
    "external",
  ), "Self::new(read_port, ProductCatalogReadProfile::External)", "external selection");
  require(sources.identityTypes, "pub tenant_id: Uuid", "required response tenant scope");
  require(sources.bindings, "pub struct ProductPricingReadBindings", "portable selected Product authority");
  require(sources.service, "product_catalog_read_runtime: crate::PricingProductReadBindings", "Pricing stores ports instead of Product runtime");
  forbid(sources.identities, "sea_orm::", "pure identity response validation has no ORM");
  forbid(sources.bindings, "sea_orm::", "portable Pricing binding has no ORM");
  require(functionBody(sources.productRuntime, "from"), "runtime.variant_identity_read_port()", "selected identity preserved during compatibility conversion");

  for (const marker of [
    "response.len() != request.variant_ids.len()",
    "identity.tenant_id != tenant_id",
    "identity.variant_id != *expected",
    "identity.product_id != id",
  ]) {
    require(functionBody(
      sources.identities,
      "validate_variant_identities_response",
    ), marker, "exact owner response correlation");
  }
  for (const marker of [
    "products.contains(&identity.product_id)",
    "seen.insert(identity.variant_id)",
    "*count > MAX_VARIANT_IDENTITY_BATCH",
  ]) {
    require(functionBody(
      sources.identities,
      "validate_product_variant_identity_list_response",
    ), marker, "bounded page identity correlation");
  }

  const identity = functionBody(
    sources.service,
    "read_product_variant_identities",
  );
  require(identity, ".read_variant_identities(context.clone(), request.clone())", "original delegated identity context");
  require(identity, "validate_variant_identities_response(context, request, &identities)", "verified exact response");
  require(identity, ".map_err(projections::pricing_identity_port_error)", "static Pricing identity dependency envelope");
  const getter = functionBody(sources.service, "variant_identity_read_port");
  require(getter, "self.product_catalog_read_runtime .variant_identity_read_port() .ok_or_else", "selected capability only");
  require(getter, '"pricing.product_identity_capability_unavailable"', "missing capability is an explicit refusal");
  forbid(
    sources.service,
    "CatalogService::new",
    "Pricing must not reconstruct Product catalog reads",
  );
  forbid(sources.service, "rustok_product::", "Pricing service must use Product ports only");
  require(functionBody(sources.service, "preview_scoped_percentage_discount"),
    "self.ensure_variant_tenant(&txn, tenant_id, variant_id)", "native discount preview proves explicit tenant in price snapshot");
  require(functionBody(sources.service, "resolve_admitted_catalog_prices_in"),
    ".read_variant_parents_in_tx(txn, tenant_id, &variant_ids)",
    "admitted quote uses selected Product transaction reference");
  require(functionBody(sources.service, "resolve_admitted_catalog_prices_in"),
    "validate_admitted_variant_references(tenant_id, &variant_ids, &identities)",
    "admitted quote verifies native SKU proof");

  forbid(getter, "in_process", "no missing-capability local fallback");
  const quote = functionBody(
    sources.ports,
    "resolve_product_prices_in_context",
  );
  before(
    quote,
    "read_product_variant_identities",
    "resolve_price_snapshot",
    "SKU proof before price rows",
  );
  const page = functionBody(sources.service, "list_storefront_product_pricing");
  require(page, "self .product_catalog_read_runtime .read_port() .list_legacy_storefront_products", "selected inspection catalog");
  require(page, "identity_port .list_product_variant_identities(context.clone(), identity_request.clone())", "selected page identities");
  before(
    page,
    "validate_product_variant_identity_list_response",
    "price::Entity::find()",
    "page proof before price rows",
  );
  require(page, ".map_err(pricing_catalog_port_error)", "static catalog dependency envelope");
  require(page, ".map_err(pricing_identity_port_error)", "static page identity dependency envelope");
  require(page, "resolution::validate_row(&price, &price.currency_code, None)", "one canonical stored-money validator for inspection");
  const decrement = functionBody(
    sources.nativeDecrement,
    "storefront_cart_decrement_line_item",
  );
  require(decrement, "super::buyer_native::selected_cart_workflow(&scope.host, port)", "native decrement selected Pricing facade");
  require(decrement, ".update_line_item_quantity(", "native decrement shared quantity workflow");
  require(decrement, "super::buyer_native::port_context(&scope,", "native decrement actual caller context");
  require(functionBody(
    sources.nativeCart,
    "port_context",
  ), "scope.request.correlation_id.clone()", "native caller correlation");
  require(functionBody(
    sources.nativeCart,
    "port_context",
  ), "scope.request.locale.clone()", "native string caller locale");
  forbid(
    decrement,
    "cart.locale_code.clone()",
    "optional Cart locale must not enter a string constructor",
  );
  forbid(
    decrement,
    "PricingService::new",
    "no native decrement embedded substitution",
  );
  forbid(decrement, '"en"', "no fabricated decrement locale");
  const workflow = functionBody(sources.nativeCart, "selected_cart_workflow");
  for (const marker of [
    "Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>",
    "Option<Arc<dyn rustok_pricing_ports::PricingReadPort>>",
    "Option<Arc<dyn rustok_inventory_ports::InventoryReservationPort>>",
    ".flatten()", ".ok_or_else(unavailable)?",
  ]) require(workflow, marker, "native Cart selected owner capabilities");
  for (const name of ["nativeCart", "nativeDecrement", "nativeBuyer", "nativePricing", "nativeAdmin"]) {
    forbid(sources[name], "ProductCatalogReadRuntime::in_process(", name + ": no implicit Product owner");
  }
  for (const name of ["nativeCart", "nativeDecrement", "nativeBuyer", "nativePricing", "nativeAdmin"]) {
    forbid(sources[name], "in_process_pricing_read_port(", name + ": no implicit Pricing owner");
  }
  forbid(sources.nativeAdmin, "PricingService::new", "Pricing Admin may not construct a native owner");
  forbid(sources.nativeAdmin, "app_ctx.db()", "Pricing Admin may not read Pricing storage");
  forbid(sources.nativeAdmin, "app_ctx.db_clone()", "Pricing Admin may not reconstruct private storage");
  forbid(sources.nativeAdmin, "in_process_pricing_write_port(", "Pricing Admin may not synthesize a writer");
  const writeContext = functionBody(sources.nativeAdmin, "pricing_admin_write_context");
  require(writeContext, "pricing_admin_read_context(tenant, auth, request, &locale)?", "Pricing Admin command trusted request context");
  require(writeContext, ".with_idempotency_key(", "Pricing Admin command identity");
  require(writeContext, "context.channel = channel_slug;", "Pricing Admin explicit command scope");
  require(functionBody(sources.nativeAdmin, "pricing_admin_write_call"), "tokio::time::timeout(PRICING_ADMIN_WRITE_DEADLINE, future)", "Pricing Admin bounded write wait");
  require(sources.nativeAdmin, ".list_admin_product_pricing(", "Pricing Admin selected catalog list");
  const writer = functionBody(sources.nativeAdmin, "selected_pricing_write_port");
  require(writer, "Option<std::sync::Arc<dyn rustok_pricing_ports::PricingWritePort>>", "Pricing Admin selected write port");
  require(writer, ".flatten()", "Pricing Admin authoritative optional write port");
  for (const operation of ["upsert_variant_price", "apply_variant_discount", "set_price_list_percentage_rule", "set_price_list_scope"]) {
    require(sources.nativeAdmin, "." + operation + "(", "Pricing Admin selected command " + operation);
  }
  const adminSelector = functionBody(sources.nativeAdmin, "selected_pricing_read_port");
  require(adminSelector, "Option<std::sync::Arc<dyn rustok_pricing_ports::PricingReadPort>>", "Pricing Admin selected read port");
  require(adminSelector, ".flatten()", "Pricing Admin authoritative optional read port");
  const adminQuote = functionBody(sources.nativeAdmin, "validate_admin_quote_snapshot");
  for (const marker of ["actual != expected", "snapshot.items.len() != expected.len()", "item.product_id != product_id", "!scope_matches"]) {
    require(adminQuote, marker, "Pricing Admin quote identity and scope");
  }
  const cartInput = functionBody(sources.resolver, "build_cart_quote_input");
  const cartScope = functionBody(sources.resolver, "cart_pricing_context");
  for (const [marker, label] of [
    [
      "Uuid::parse_str(&context.tenant_id).ok() != Some(cart.tenant_id)",
      "Cart quote tenant binding",
    ],
    ["line.cart_id != cart.id", "Cart quote line binding"],
    [
      "cart.locale_code.as_deref().unwrap_or(&context.locale)",
      "saved-or-caller Cart locale",
    ],
    [
      "context.locale = normalize_locale_tag(locale)",
      "canonical Cart locale admission",
    ],
    [
      "context.channel = cart.channel_slug.clone();",
      "Cart channel replaces page context",
    ],
    ["channel_id: cart.channel_id", "saved Cart channel ID only"],
    ["channel_slug: cart.channel_slug.clone()", "saved Cart channel slug only"],
    ["price_list_id: None", "no explicit preview handoff to Cart"],
  ])
    require([
      "saved-or-caller Cart locale",
      "canonical Cart locale admission",
      "Cart channel replaces page context",
    ].includes(label)
      ? cartScope
      : cartInput, marker, label);
  forbid(cartInput, "PortContext::new", "Cart quote retains caller metadata");
  forbid(
    cartInput,
    ".or(request_context",
    "Cart quote must not borrow page scope",
  );
  const cartRead = functionBody(
    sources.resolver,
    "read_storefront_cart_line_quote",
  );
  before(
    cartRead,
    "build_cart_quote_input",
    ".resolve_product_price",
    "Cart admission before quote IO",
  );
  require(cartRead, "cart_quote_matches(&request, &quote)", "all repricers correlate owner quote before writing");
  require(functionBody(
    sources.resolver,
    "checkout_resolution_error",
  ), "public.message, error.retryable", "checkout owner retryability");
  require(sources.resolver, "self.context.clone()", "staged Pricing keeps captured caller context");
  require(sources.staged, "cart_port_context.clone()", "staged Pricing captures admitted Cart context");
  forbid(
    sources.resolver,
    "checkout_pricing_port_context",
    "no synthetic staged caller reconstruction",
  );
  require(functionBody(
    sources.staged,
    "map_owner_port_error",
  ), "PortErrorKind::Unavailable | PortErrorKind::Timeout if error.retryable", "staged permanent refusals are not transient");
  require(functionBody(
    sources.staged,
    "map_checkout_error",
  ), "crate::CheckoutError::BoundaryFailure { retryable: true, .. }", "final staged boundary keeps retryable Cart pricing failures");
  require(sources.mountedRuntime, "error.owner_retryable().unwrap_or(policy.retryable)", "mounted runtime keeps typed owner retryability");
  require(functionBody(
    sources.cartErrors,
    "cart_port_error",
  ), "let retryable = error.retryable", "GraphQL Cart retains Pricing retryability");
  for (const name of ["restReprice", "typedReprice"]) {
    require(sources[
      name
    ], "crate::read_storefront_cart_line_quote(", `${name}: shared saved-Cart pricing reader`);
  }
  require(sources.checkoutRuntime, "crate::prepare_storefront_cart_context(", "native context/payment preparation uses selected batch quotes before its single Cart write");
  require(functionBody(sources.checkoutRuntime, "with_host_pricing_read_port"),
    "host.shared_get::<Option<Arc<dyn PricingReadPort>>>()",
    "host-selected Pricing capability binding");
  require(functionBody(sources.checkoutRuntime, "with_host_pricing_read_port"),
    ".unwrap_or_else(|| host.shared_get::<Arc<dyn PricingReadPort>>())",
    "present None must refuse Pricing; only missing optional slot uses legacy explicit input");

  require(functionBody(sources.checkoutRuntime, "pricing_read_port"),
    "self.pricing_read_port.as_deref().ok_or_else(",
    "checkout missing Pricing refuses rather than reconstructing");
  require(functionBody(sources.checkoutRuntime, "selected_pricing_read_port"),
    "self.pricing_read_port.clone()",
    "durable checkout captures the same Pricing authority");
  const stagedQuote = functionBody(sources.resolver, "resolve_checkout_pricing");
  before(stagedQuote, "self.pricing.as_deref().ok_or_else(", "read_storefront_cart_line_quote(",
    "durable checkout repricing requires selected Pricing before quote IO");
  for (const name of ["checkoutRuntime", "resolver", "staged", "nativePayment", "nativeShipping"]) {
    forbid(sources[name], "in_process_pricing_read_port(", `${name}: no reconstructed Pricing owner`);
    forbid(sources[name], "PricingService::new(", `${name}: no reconstructed Pricing service`);
  }

  for (const name of ["restCart", "mutations"]) {
    require(sources[
      name
    ], ".prepare_line_item_quantity(", `${name}: shared quantity observation workflow`);
  }
  require(sources.typedReprice, "pricing_read_port.map(super::cart::contextual_pricing_read_port)", "mounted GraphQL repricing preserves selected port and diagnostics");
  require(sources.typedReprice, "public_graphql_error(failure.error.retryable)", "typed GraphQL repricing keeps owner retryability");
  const admin = functionBody(
    sources.service,
    "get_admin_product_pricing_with_locale_fallback",
  );
  before(
    admin,
    "validate_pricing_product_projection",
    "price::Entity::find()",
    "admin inspection proof before price rows",
  );
  require(admin, ".read_product_projection( context.clone()", "admin caller context");

  for (const [kind, wrapper] of [
    ["read", sources.read],
    ["write", sources.write],
  ]) {
    require(wrapper, "product_runtime: impl Into<crate::PricingProductReadBindings>", `mandatory ${kind} composition dependency`);
    require(wrapper,
      "PricingService::new_with_product_catalog_read_runtime(db, event_bus, product_runtime)",
      `selected ${kind} service dependency`);
    forbid(wrapper, "rustok_product::", `${kind} facade must consume the portable Product binding`);
    forbid(wrapper, "PricingService::new(", `${kind} facade must not allocate embedded fallback`);
    require(
      wrapper,
      `pub fn in_process_pricing_${kind}_port(`,
      `canonical in-process ${kind} provider constructor`,
    );
  }
  require(sources.read, ".with_region_read_port(region)", "selected Region read service dependency");
  forbid(sources.service, "rustok_region::", "Pricing must not reconstruct or read Region storage directly");
  before(quote, ".region_read_port()?", "resolve_price_snapshot", "selected Region proof before price rows");
  before(quote, "value.region.tenant_id != tenant_id", "resolve_price_snapshot", "correlated Region projection before price rows");
  const budgets =
    sources.read.match(/crate::ports::read_with_deadline\(/g) ?? [];
  if (budgets.length !== 9)
    failures.push(
      "all nine canonical Pricing read operations must retain a caller wait budget",
    );
  require(functionBody(
    sources.service,
    "require_embedded_variant_state",
  ), '"pricing.product_write_capability_unavailable"', "no fabricated external SKU writer");
  require(sources.publicError, "retryable: owner_retryable", "owner retryability is not reinterpreted");

  for (const [source, marker, label] of [
    [
      sources.http,
      "self.selected_product_catalog_read_port",
      "HTTP selected runtime getter",
    ],
    [
      sources.restCart,
      "runtime.pricing_read_port()?",
      "REST Cart composition",
    ],
    [
      sources.restReprice,
      "pricing_read_port: Option<&dyn PricingReadPort>",
      "REST context repricing",
    ],
    [
      sources.query,
      "selected_pricing_query_port(ctx)",
      "GraphQL queries",
    ],
    [
      sources.mutations,
      "selected_pricing_read_port(",
      "GraphQL Cart mutations",
    ],
    [
      sources.queryShim,
      "crate::graphql_runtime::selected_pricing_read_port(ctx)",
      "GraphQL query facade",
    ],
    [
      sources.cartShim,
      "Arc::new(ContextualPricingReadPort { inner })",
      "GraphQL Cart facade",
    ],
    [
      sources.checkoutRuntime,
      "let pricing = runtime.pricing_read_port()?;",
      "checkout preparation repricing",
    ],
    [
      sources.resolver,
      "let pricing = self.pricing.as_deref().ok_or_else(",
      "durable checkout repricing",
    ],
    [
      sources.staged,
      "StorefrontCheckoutPricingResolver::new(runtime.selected_pricing_read_port(), cart_port_context.clone())",
      "staged resolver capability capture",
    ],
    [
      sources.staged,
      "runtime.selected_product_catalog_read_port()",
      "same selected staged Product read port",
    ],
    [
      sources.nativeBuyer,
      "selected_pricing_read_port(&scope)",
      "Product native buyer quote",
    ],
    [
      sources.nativeCart,
      "selected_cart_workflow(&scope.host, port)",
      "Cart native add",
    ],
    [
      sources.nativePricing,
      "shared_get::<Option<std::sync::Arc<dyn PricingReadPort>>>()",
      "Pricing native atlas",
    ],
    [
      sources.nativeAdmin,
      "let pricing_read_port = selected_pricing_read_port(&app_ctx)?;",
      "one selected Pricing read capability for metadata and quote",
    ],
    [
      sources.nativeAdmin,
      "pricing_admin_read_context(",
      "original native admin caller",
    ],
    [
      sources.nativeOrder,
      "from_host_shipping_option_reader(&runtime_ctx, event_bus)",
      "native staged completion",
    ],
    [
      sources.nativePayment,
      ".with_host_pricing_read_port(&runtime_ctx)",
      "native payment preparation",
    ],
    [
      sources.nativeShipping,
      ".with_host_pricing_read_port(&runtime_ctx)",
      "native shipping repricing",
    ],
  ])
    require(source, marker, label);

  for (const name of ["restCart", "restReprice", "query", "mutations", "queryShim", "cartShim", "pricingMutations", "typedReprice"]) {
    forbid(sources[name], "in_process_pricing_read_port(", name + ": must not reconstruct Pricing");
    forbid(sources[name], "in_process_pricing_write_port(", name + ": must not reconstruct Pricing writes");
    forbid(sources[name], "ProductCatalogReadRuntime", name + ": must not carry Product runtime");
  }
  require(sources.graphqlRuntime, "return data.pricing_read_port.clone()", "mounted Pricing read is authoritative");
  require(sources.graphqlRuntime, "return data.pricing_write_port.clone()", "mounted Pricing write is authoritative");
  require(sources.graphqlRuntime, "host.shared_get::<Option<Arc<dyn rustok_pricing_ports::PricingReadPort>>>().unwrap_or_else(||", "explicit None cannot revive Pricing read");
  require(sources.graphqlRuntime, "host.shared_get::<Option<Arc<dyn rustok_pricing_ports::PricingWritePort>>>().unwrap_or_else(||", "explicit None cannot revive Pricing write");
  require(sources.pricingMutations, "selected_pricing_write_port(", "selected Pricing command binding");
  require(sources.host, "if has_read_override { return None; }", "custom read must not synthesize local write");
  require(sources.host, "if has_write_override { return None; }", "custom write must not synthesize local read");
  forbid(sources.graphqlRuntime, "CURRENT_COMMERCE_PRODUCT_CATALOG_READ_RUNTIME", "GraphQL mounted runtime must not retain Product owner");
  forbid(sources.graphqlRuntime, "product_catalog_read_runtime: ProductCatalogReadRuntime", "GraphQL runtime data must not carry Product owner");
  forbid(sources.http, "product_catalog_read_runtime: rustok_product::ProductCatalogReadRuntime", "REST runtime data must not carry Product owner");
  require(sources.graphqlRuntime, "return data.product_detail_read_port.clone()", "selected decorated detail is authoritative");
  // Relations and Bundles now own the selected structural proof behind
  // their public commands. Commerce must not retain a native Product carrier.
  forbid(sources.graphqlRuntime, "NativeProductStructuralReferencePort", "Commerce does not own a Product structural proof");
  for (const [owner, type] of [["bundles", "BundlesWrite"], ["relations", "RelationsWrite"]]) {
    require(functionBody(sources.graphqlRuntime, `selected_${owner}_write_port`),
      `return data.${owner}_write_port.clone()`, "selected structural owner command is authoritative");
    require(functionBody(sources.graphqlRuntime, `selected_${owner}_write_from_host`),
      `host.shared_get::<Option<${type}>>().unwrap_or_else(|| host.shared_get::<${type}>())`,
      "explicit None cannot revive a structural owner command");
  }
  require(sources.graphqlRuntime, "host.shared_get::<Option<rustok_product_ports::ProductStorefrontCatalogListRuntime>>().unwrap_or_else(||", "explicit None cannot revive Product list");
  require(sources.graphqlRuntime, "host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>>().unwrap_or_else(||", "explicit None cannot revive Product detail");
  require(sources.http, "selected_product_detail_from_host(runtime)", "REST selected detail binding");

  return failures;
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const root =
    process.env.RUSTOK_VERIFY_REPO_ROOT?.trim() ||
    fileURLToPath(new URL("../../", import.meta.url));
  const sources = Object.fromEntries(
    Object.entries(sourcePaths).map(([name, relative]) => [
      name,
      readSource(root, relative),
    ]),
  );
  const failures = verifyPricingProductIdentityContext(sources);
  if (failures.length) {
    console.error(
      "Selected Product/Pricing identity source verification failed:\n" +
        failures.map((failure) => `✗ ${failure}`).join("\n"),
    );
    process.exitCode = 1;
  } else {
    console.log(
      "✔ Selected Product capabilities, tenant/SKU response correlation, bounded Pricing facades and actual consumer composition retain one money engine; source only, not execution evidence",
    );
  }
}
