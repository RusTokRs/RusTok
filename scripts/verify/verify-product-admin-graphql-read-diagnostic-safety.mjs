#!/usr/bin/env node

import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? path.resolve(configuredRoot)
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (relativePath) => readFileSync(path.join(root, relativePath), "utf8");
const failures = [];

const requireText = (source, value, label) => {
  const matches = value instanceof RegExp ? value.test(source) : source.includes(value);
  if (!matches) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const countText = (source, value) => source.split(value).length - 1;
const between = (source, start, end, label) => {
  const from = source.indexOf(start);
  const to = end ? source.indexOf(end, from + start.length) : source.length;
  if (from < 0 || to < 0) {
    failures.push(`${label}: could not isolate ${start}${end ? ` before ${end}` : ""}`);
    return "";
  }
  return source.slice(from, to);
};

const paths = {
  cargo: "crates/modules/rustok-product/admin/Cargo.toml",
  facade: "crates/modules/rustok-product/admin/src/catalog_transport.rs",
  safety: "crates/modules/rustok-product/admin/src/transport/graphql_error_safety.rs",
  legacy: "crates/modules/rustok-product/admin/src/transport.rs",
  listGraphql: "crates/modules/rustok-product/admin/src/transport/admin_catalog_graphql.rs",
  native: "crates/modules/rustok-product/admin/src/transport/native_server_adapter.rs",
  graphql: "crates/modules/rustok-product/admin/src/transport/graphql_adapter.rs",
  graphqlHttp: "crates/ui/rustok-graphql/src/lib.rs",
  // The live Product Admin surface is the mounted page set; the Leptos adapter
  // module stays in the union so both the mounted pages and the reference
  // adapter are checked for canonical-facade resource composition.
  uiFiles: [
    "crates/modules/rustok-product/admin/src/ui/leptos.rs",
    "crates/modules/rustok-product/admin/src/ui/mod.rs",
    "crates/modules/rustok-product/admin/src/ui/product_grid.rs",
    "crates/modules/rustok-product/admin/src/ui/product_editor.rs",
    "crates/modules/rustok-product/admin/src/ui/attributes.rs",
    "crates/modules/rustok-product/admin/src/ui/categories.rs",
    "crates/modules/rustok-product/admin/src/ui/catalog_admin.rs",
  ],
  catalogGuard: "scripts/verify/verify-product-admin-catalog-options-error-safety.mjs",
  primaryEvidence:
    "crates/modules/rustok-product/contracts/evidence/admin-primary-graphql-read-error-safety-source.json",
  primaryReview:
    "crates/modules/rustok-product/contracts/evidence/admin-primary-graphql-read-error-safety-source-review.json",
  primaryDoc: "crates/modules/rustok-product/docs/admin-primary-graphql-read-error-safety.md",
  categoryEvidence:
    "crates/modules/rustok-product/contracts/evidence/admin-category-graphql-read-error-safety-source.json",
  categoryReview:
    "crates/modules/rustok-product/contracts/evidence/admin-category-graphql-read-error-safety-source-review.json",
  categoryDoc: "crates/modules/rustok-product/docs/admin-category-graphql-read-error-safety.md",
  masterPlan: "crates/modules/rustok-commerce/docs/implementation-plan.md",
};

const cargo = read(paths.cargo);
const facade = read(paths.facade);
const safety = read(paths.safety);
const legacy = read(paths.legacy);
const listGraphql = read(paths.listGraphql);
const native = read(paths.native);
const graphql = read(paths.graphql);
const graphqlHttp = read(paths.graphqlHttp);
const ui = paths.uiFiles.map((relativePath) => read(relativePath)).join("\n");
const catalogGuard = read(paths.catalogGuard);
const primaryEvidence = JSON.parse(read(paths.primaryEvidence));
const primaryReview = JSON.parse(read(paths.primaryReview));
const primaryDoc = read(paths.primaryDoc);
const categoryEvidence = JSON.parse(read(paths.categoryEvidence));
const categoryReview = JSON.parse(read(paths.categoryReview));
const categoryDoc = read(paths.categoryDoc);
const masterPlan = read(paths.masterPlan);

requireText(cargo, "uuid.workspace = true", `${paths.cargo}: correlation UUID dependency`);
requireText(cargo, "tracing.workspace = true", `${paths.cargo}: diagnostics dependency`);
for (const marker of [
  "graphql_error_safety",
  /^use rustok_graphql::(?:GraphqlHttpError|\{[^}]*\bGraphqlHttpError\b[^}]*\});/m,
]) {
  requireText(facade, marker, `${paths.facade}: typed policy wiring`);
}

const readBlock = between(
  safety,
  "struct GraphqlReadContext",
  "struct GraphqlMutationContext",
  paths.safety,
);
const mutationBlock = safety.slice(safety.indexOf("struct GraphqlMutationContext"));

const selectedReadBoundary = between(
  safety,
  "const SELECTED_PRODUCT_ADMIN_READ_BOUNDARY",
  "const SELECTED_PRODUCT_ADMIN_MUTATION_BOUNDARY",
  paths.safety,
);
for (const marker of ['"product_admin_native_reads"', '"product_admin_graphql_reads"']) {
  requireText(selectedReadBoundary, marker, `${paths.safety}: selected read boundary`);
}

for (const marker of [
  'const PRODUCT_ADMIN_GRAPHQL_BOUNDARY: &str = "product_admin_primary_graphql_reads";',
  "context.boundary = SELECTED_PRODUCT_ADMIN_READ_BOUNDARY;",
  "SELECTED_PRODUCT_ADMIN_TRANSPORT",
  "struct GraphqlReadContext",
  "boundary: &'static str",
  "selected_transport: &'static str",
  "category_id_length: Option<usize>",
  "vendor_length: Option<usize>",
  "attribute_filter_count: Option<usize>",
  "Uuid::new_v4()",
  '"product-admin-graphql:{operation}:{}"',
  "fn map_error(&self, error: GraphqlHttpError)",
  "GraphqlHttpError::Network",
  "GraphqlHttpError::Http(_)",
  "GraphqlHttpError::Unauthorized",
  "GraphqlHttpError::Graphql(_)",
  "let error_payload_length = match &error",
  "GraphqlHttpError::Http(value) | GraphqlHttpError::Graphql(value)",
  "Some(value.chars().count())",
  "GraphqlHttpError::Network | GraphqlHttpError::Unauthorized => None",
  "let error_payload_present = error_payload_length.is_some_and(|length| length > 0);",
  "error_payload_present,",
  "error_payload_length = ?error_payload_length",
  "tracing::error!(",
  "tracing::warn!(",
  "correlation_id_present = !self.correlation_id.is_empty()",
  "correlation_id_length = self.correlation_id.chars().count()",
  "token_present = self.token_present",
  "tenant_slug_length = ?self.tenant_slug_length",
  "tenant_id_length = ?self.tenant_id_length",
  "resource_id_length = ?self.resource_id_length",
  "category_id_length = ?self.category_id_length",
  "locale_length = ?self.locale_length",
  "search_length = ?self.search_length",
  "status_length = ?self.status_length",
  "currency_code_length = ?self.currency_code_length",
  "selected_transport = self.selected_transport",
  "error_kind,",
  "code,",
  "boundary = self.boundary",
  '"Product admin service is temporarily unavailable"',
  '"Product admin request could not be completed"',
  '"product.admin_transport_network_unavailable"',
  '"product.admin_transport_http_unavailable"',
  '"product.admin_transport_authentication_required"',
  '"product.admin_transport_request_rejected"',
  "public_error",
]) {
  requireText(readBlock, marker, `${paths.safety}: bounded read diagnostic contract`);
}

for (const marker of [
  "raw_error = ?error",
  "raw_error = %error",
  "error = ?error",
  "error = %error",
  "parsed_error = ?",
  "internal_message = %",
]) {
  forbidText(readBlock, marker, `${paths.safety}: complete read error payload`);
}
for (const marker of [
  "token = %",
  "token = ?",
  "tenant_slug = %",
  "tenant_slug = ?",
  "tenant_id = %",
  "tenant_id = ?",
  "resource_id = %",
  "resource_id = ?",
  "category_id = %",
  "category_id = ?",
  "locale = %",
  "locale = ?",
  "search = %",
  "search = ?",
  "status = %",
  "status = ?",
  "currency_code = %",
  "currency_code = ?",
]) {
  forbidText(readBlock, marker, `${paths.safety}: raw read request value`);
}
forbidText(
  mutationBlock,
  "raw_error = ?error",
  `${paths.safety}: primary mutation diagnostics must not log the complete typed error`,
);

const primaryOperations = [
  {
    name: "fetch_bootstrap",
    start: "pub(crate) async fn fetch_bootstrap(",
    end: "pub async fn fetch_catalog_search_options(",
    context: "GraphqlReadContext::for_bootstrap(",
    call: "legacy::fetch_bootstrap(token, tenant_slug)",
  },
  {
    name: "fetch_products",
    start: "pub(crate) async fn fetch_products(",
    end: "pub(crate) async fn fetch_product(",
    context: "GraphqlReadContext::for_products(",
    call: "admin_catalog_graphql::fetch_products(",
  },
  {
    name: "fetch_product",
    start: "pub(crate) async fn fetch_product(",
    end: "pub(crate) async fn fetch_product_pricing(",
    context: "GraphqlReadContext::for_product(",
    call: "legacy::fetch_product(token, tenant_slug, tenant_id, id, locale)",
  },
  {
    name: "fetch_product_pricing",
    start: "pub(crate) async fn fetch_product_pricing(",
    end: "pub(crate) async fn fetch_shipping_profiles(",
    context: "GraphqlReadContext::for_product_pricing(",
    call: "legacy::fetch_product_pricing(",
  },
];
for (const operation of primaryOperations) {
  const block = between(facade, operation.start, operation.end, paths.facade);
  for (const marker of [operation.context, operation.call, ".map_err(|error| context.map_error(error))"]) {
    requireText(block, marker, `${paths.facade}: ${operation.name} final read boundary`);
  }
  const contextIndex = block.indexOf(operation.context);
  const callIndex = block.indexOf(operation.call);
  if (!(contextIndex >= 0 && callIndex >= 0 && contextIndex < callIndex)) {
    failures.push(`${paths.facade}: ${operation.name} context must precede GraphQL execution`);
  }
}
const shippingStart = facade.indexOf("pub(crate) async fn fetch_shipping_profiles(");
const shipping = shippingStart < 0 ? "" : facade.slice(shippingStart);
for (const marker of [
  "GraphqlReadContext::for_shipping_profiles(",
  "legacy::fetch_shipping_profiles(token, tenant_slug, tenant_id)",
  ".map_err(|error| context.map_error(error))",
]) {
  requireText(shipping, marker, `${paths.facade}: shipping final read boundary`);
}
if (
  shipping.indexOf("GraphqlReadContext::for_shipping_profiles(") >
  shipping.indexOf("legacy::fetch_shipping_profiles(")
) {
  failures.push(`${paths.facade}: shipping context must precede GraphQL execution`);
}
if (countText(facade, ".map_err(|error| context.map_error(error))") !== 6) {
  failures.push(`${paths.facade}: expected five primary read mappers plus catalog-options mapper`);
}

const productsBlock = between(
  facade,
  "pub(crate) async fn fetch_products(",
  "pub(crate) async fn fetch_product(",
  paths.facade,
);
const nativeProfile = '#[cfg(any(feature = "ssr", feature = "hydrate"))]';
const graphqlProfile = '#[cfg(not(any(feature = "ssr", feature = "hydrate")))]';
const nativeProductsBlock = between(productsBlock, nativeProfile, graphqlProfile, paths.facade);
for (const marker of [
  "admin_catalog_native::fetch_products(",
  "context.map_error(GraphqlHttpError::Graphql(error.to_string()))",
]) {
  requireText(nativeProductsBlock, marker, `${paths.facade}: product-list native profile`);
}
forbidText(
  nativeProductsBlock,
  "admin_catalog_graphql::fetch_products(",
  `${paths.facade}: native Product list must preserve its selected transport on error`,
);
const graphqlProductsBlock = between(productsBlock, graphqlProfile, null, paths.facade);
for (const marker of [
  "admin_catalog_graphql::fetch_products(",
  "context.map_error(error)",
]) {
  requireText(graphqlProductsBlock, marker, `${paths.facade}: product-list GraphQL profile`);
}
const productsNativeIndex = productsBlock.indexOf("admin_catalog_native::fetch_products(");
const productsContextIndex = productsBlock.indexOf("GraphqlReadContext::for_products(");
const productsGraphqlIndex = productsBlock.indexOf("admin_catalog_graphql::fetch_products(");
if (!(productsContextIndex >= 0 && productsContextIndex < productsNativeIndex && productsNativeIndex < productsGraphqlIndex)) {
  failures.push(`${paths.facade}: product-list context/native/GraphQL selected order drift`);
}
forbidText(
  graphqlProductsBlock,
  "admin_catalog_native::fetch_products(",
  `${paths.facade}: Product list GraphQL profile must not call the native adapter`,
);

const categoryOperations = [
  {
    name: "fetch_product_attributes",
    start: "pub(crate) async fn fetch_product_attributes(",
    facadeEnd: "pub(crate) async fn fetch_catalog_categories(",
    legacyEnd: "pub(crate) async fn fetch_catalog_categories(",
    context: "GraphqlReadContext::for_product_attributes(",
    facadeCall: "legacy::fetch_product_attributes(token, tenant_slug, tenant_id, locale)",
    nativeCall: "native_server_adapter::fetch_product_attributes(",
    graphqlCall: "graphql_adapter::fetch_product_attributes(",
  },
  {
    name: "fetch_catalog_categories",
    start: "pub(crate) async fn fetch_catalog_categories(",
    facadeEnd: "pub(crate) async fn fetch_attribute_schemas(",
    legacyEnd: "fn structural_category_options(",
    context: "GraphqlReadContext::for_catalog_categories(",
    facadeCall: "legacy::fetch_catalog_categories(token, tenant_slug, tenant_id, locale)",
    nativeCall: "native_server_adapter::fetch_catalog_categories(",
    graphqlCall: "graphql_adapter::fetch_catalog_categories(",
  },
  {
    name: "fetch_attribute_schemas",
    start: "pub(crate) async fn fetch_attribute_schemas(",
    facadeEnd: "pub(crate) async fn fetch_effective_product_form(",
    legacyEnd: "pub(crate) async fn fetch_effective_product_form(",
    context: "GraphqlReadContext::for_attribute_schemas(",
    facadeCall: "legacy::fetch_attribute_schemas(token, tenant_slug, tenant_id, locale)",
    nativeCall: "native_server_adapter::fetch_attribute_schemas(",
    graphqlCall: "graphql_adapter::fetch_attribute_schemas(",
  },
  {
    name: "fetch_effective_product_form",
    start: "pub(crate) async fn fetch_effective_product_form(",
    facadeEnd: "pub(crate) async fn fetch_product_attribute_values(",
    legacyEnd: "pub(crate) async fn fetch_product_attribute_values(",
    context: "GraphqlReadContext::for_effective_product_form(",
    facadeCall: "legacy::fetch_effective_product_form(",
    nativeCall: "native_server_adapter::fetch_effective_product_form(",
    graphqlCall: "graphql_adapter::fetch_effective_product_form(",
  },
  {
    name: "fetch_product_attribute_values",
    start: "pub(crate) async fn fetch_product_attribute_values(",
    facadeEnd: "pub(crate) async fn create_product(",
    legacyEnd: "pub(crate) async fn create_product(",
    context: "GraphqlReadContext::for_product_attribute_values(",
    facadeCall: "legacy::fetch_product_attribute_values(",
    nativeCall: "native_server_adapter::fetch_product_attribute_values(",
    graphqlCall: "graphql_adapter::fetch_product_attribute_values(",
  },
];
for (const operation of categoryOperations) {
  const facadeBlock = between(facade, operation.start, operation.facadeEnd, paths.facade);
  for (const marker of [
    operation.context,
    operation.facadeCall,
    ".map_err(|failure| context.map_error(failure))",
  ]) {
    requireText(facadeBlock, marker, `${paths.facade}: ${operation.name} final read boundary`);
  }
  const contextIndex = facadeBlock.indexOf(operation.context);
  const callIndex = facadeBlock.indexOf(operation.facadeCall);
  if (!(contextIndex >= 0 && callIndex >= 0 && contextIndex < callIndex)) {
    failures.push(`${paths.facade}: ${operation.name} context must precede selected transport executor`);
  }

  const legacyBlock = between(legacy, operation.start, operation.legacyEnd, paths.legacy);
  for (const marker of [
    '#[cfg(any(feature = "ssr", feature = "hydrate"))]',
    operation.nativeCall,
    '#[cfg(not(any(feature = "ssr", feature = "hydrate")))]',
    operation.graphqlCall,
  ]) {
    requireText(legacyBlock, marker, `${paths.legacy}: ${operation.name} selected transport`);
  }
  forbidText(legacyBlock, "Err(_) =>", `${paths.legacy}: ${operation.name} must not retry through another transport`);
  forbidText(legacyBlock, "match native_server_adapter::", `${paths.legacy}: ${operation.name} must not use native-first fallback`);
  const nativeIndex = legacyBlock.indexOf(operation.nativeCall);
  const graphqlIndex = legacyBlock.indexOf(operation.graphqlCall);
  if (!(nativeIndex >= 0 && graphqlIndex >= 0 && nativeIndex < graphqlIndex)) {
    failures.push(`${paths.legacy}: ${operation.name} selected transport branch order drift`);
  }
}
if (countText(facade, ".map_err(|failure| context.map_error(failure))") !== 5) {
  failures.push(`${paths.facade}: expected exactly five category-read final mappers`);
}

for (const marker of [
  "graphql_adapter::fetch_bootstrap(token, tenant_slug).await",
  "graphql_adapter::fetch_product(token, tenant_slug, tenant_id, id, locale).await",
  "graphql_adapter::fetch_product_pricing(",
  "graphql_adapter::fetch_shipping_profiles(token, tenant_slug, tenant_id).await",
]) {
  requireText(legacy, marker, `${paths.legacy}: preserved primary GraphQL delegation`);
}
for (const marker of [
  "ADMIN_PRODUCT_CATALOG_QUERY",
  "build_admin_product_catalog_filter(controls, true)",
  "(Some(controls.page), Some(controls.per_page))",
]) {
  requireText(listGraphql, marker, `${paths.listGraphql}: product-list query contract`);
}
for (const marker of [
  "pub type ApiError = GraphqlHttpError;",
  "BOOTSTRAP_QUERY",
  "PRODUCT_QUERY",
  "PRODUCT_PRICING_QUERY",
  "SHIPPING_PROFILES_QUERY",
  "PRODUCT_ATTRIBUTES_QUERY",
  "CATALOG_CATEGORIES_QUERY",
  "ATTRIBUTE_SCHEMAS_QUERY",
  "EFFECTIVE_FORM_QUERY",
  "ATTRIBUTE_VALUES_QUERY",
]) {
  requireText(graphql, marker, `${paths.graphql}: retained GraphQL read contract`);
}
for (const marker of [
  "product_admin_attributes_native",
  "product_admin_categories_native",
  "product_admin_attribute_schemas_native",
  "product_admin_effective_form_native",
  "product_admin_attribute_values_native",
]) {
  requireText(native, marker, `${paths.native}: retained native read contract`);
}
for (const marker of [
  "pub enum GraphqlHttpError",
  "Graphql(String)",
  "Http(String)",
  "Unauthorized",
]) {
  requireText(graphqlHttp, marker, `${paths.graphqlHttp}: typed HTTP error contract`);
}
for (const marker of [
  "transport::fetch_bootstrap(",
  "transport::fetch_products(",
  "transport::fetch_product(",
  "transport::fetch_product_pricing(",
  "transport::fetch_shipping_profiles(",
  "transport::fetch_product_attributes(",
  "transport::fetch_catalog_categories(",
  "transport::fetch_attribute_schemas(",
  "transport::fetch_effective_product_form(",
  "transport::fetch_product_attribute_values(",
]) {
  requireText(ui, marker, `${paths.uiFiles.join(", ")}: retained UI resource composition`);
}
requireText(
  catalogGuard,
  "Product Admin catalog search-options error-safety verification failed:",
  `${paths.catalogGuard}: prior catalog-options guard remains present`,
);

const expectedPrimaryOperations = [
  "fetch_bootstrap",
  "fetch_products",
  "fetch_product",
  "fetch_product_pricing",
  "fetch_shipping_profiles",
];
const expectedCategoryOperations = [
  "fetch_product_attributes",
  "fetch_catalog_categories",
  "fetch_attribute_schemas",
  "fetch_effective_product_form",
  "fetch_product_attribute_values",
];
if (primaryEvidence.schema_version !== 1) {
  failures.push(`${paths.primaryEvidence}: schema_version must be 1`);
}
if (categoryEvidence.schema_version !== 1) {
  failures.push(`${paths.categoryEvidence}: schema_version must be 1`);
}
if (JSON.stringify(primaryEvidence.operations) !== JSON.stringify(expectedPrimaryOperations)) {
  failures.push(`${paths.primaryEvidence}: operation scope drift`);
}
if (JSON.stringify(categoryEvidence.operations) !== JSON.stringify(expectedCategoryOperations)) {
  failures.push(`${paths.categoryEvidence}: operation scope drift`);
}
for (const [evidence, label, extra] of [
  [
    primaryEvidence,
    paths.primaryEvidence,
    {
      context_before_selected_transport_call: true,
      product_list_transport_selected_by_build_profile: true,
      cross_transport_retry: false,
    },
  ],
  [
    categoryEvidence,
    paths.categoryEvidence,
    {
      final_public_wrapper: true,
      context_before_selected_transport_executor: true,
      native_selected_in_ssr_hydrate: true,
      graphql_selected_in_csr: true,
      cross_transport_retry: false,
      retry_added: false,
    },
  ],
]) {
  for (const [key, expected] of Object.entries({
    unique_correlation_id: true,
    typed_graphql_error_classification: true,
    network_static_public_envelope: true,
    http_static_public_envelope: true,
    unauthorized_static_public_envelope: true,
    graphql_static_public_envelope: true,
    raw_http_status_public: false,
    raw_graphql_message_public: false,
    complete_typed_error_logged: false,
    error_payload_shape_only: true,
    private_typed_error_classification: true,
    safe_request_shape_only: true,
    result_types_changed: false,
    graphql_documents_changed: false,
    graphql_variables_changed: false,
    response_mapping_changed: false,
    fallback_added: false,
    ...extra,
  })) {
    if (evidence.source_contract?.[key] !== expected) {
      failures.push(`${label}: source_contract.${key} must be ${expected}`);
    }
  }
  if (evidence.safe_diagnostics?.includes("private_typed_graphql_error")) {
    failures.push(`${label}: safe_diagnostics must not retain private_typed_graphql_error`);
  }
  for (const marker of [
    "error_payload_present",
    "error_payload_length",
    "correlation_id_length",
    "selected_transport",
    "vendor_length",
    "attribute_filter_count",
    "error_kind",
    "code",
    "boundary",
  ]) {
    if (!evidence.safe_diagnostics?.includes(marker)) {
      failures.push(`${label}: safe_diagnostics must include ${marker}`);
    }
  }
  for (const key of [
    "tests_run",
    "cargo_run",
    "format_run",
    "focused_verifier_run",
    "aggregate_verifier_run",
    "broad_ecommerce_verifier_run",
    "workflow_checks_run",
    "ci_run",
    "browser_runtime_proven",
    "mounted_transport_proven",
  ]) {
    if (evidence.validation?.[key] !== false) {
      failures.push(`${label}: validation.${key} must remain false`);
    }
  }
  if (!Array.isArray(evidence.execution) || evidence.execution.length !== 0) {
    failures.push(`${label}: execution must remain empty`);
  }
}

if (
  primaryReview.status !==
  "product_admin_primary_graphql_read_error_safety_source_reviewed_unvalidated"
) {
  failures.push(`${paths.primaryReview}: status mismatch`);
}
if (
  categoryReview.status !==
  "product_admin_category_graphql_read_error_safety_source_reviewed_unvalidated"
) {
  failures.push(`${paths.categoryReview}: status mismatch`);
}
for (const [doc, label] of [
  [primaryDoc, paths.primaryDoc],
  [categoryDoc, paths.categoryDoc],
]) {
  requireText(doc, "Status: **source-ready / unvalidated**", `${label}: status`);
  requireText(doc, "payload presence and character length", `${label}: bounded payload policy`);
  requireText(doc, "complete typed error is not logged", `${label}: no full payload claim`);
  requireText(doc, "GraphQL writes and status mutations", `${label}: mutation boundary remains open`);
  requireText(doc, "Product admin service is temporarily unavailable", `${label}: HTTP policy`);
  requireText(doc, "Product admin request could not be completed", `${label}: GraphQL policy`);
}
requireText(
  masterPlan,
  "Finish correlation-safe mapper cleanup",
  `${paths.masterPlan}: broad ecommerce cleanup remains open`,
);

if (failures.length > 0) {
  console.error("Product Admin GraphQL read diagnostic-safety verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "Product Admin primary and category reads retain build-profile-selected transport and UI contracts with bounded diagnostics; execution evidence remains open",
);
