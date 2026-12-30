#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-product-storefront-parity-gate] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

// Both serving transports use one host-bound Direct operation. An isolated
// comparison must not be a runtime feature.
const nativePath = 'crates/modules/rustok-product/storefront/src/transport/catalog_list_native.rs';
const graphqlPath = 'crates/modules/rustok-commerce/src/graphql/product_catalog.rs';
const native = requireMarkers(nativePath, [
  '.shared_get::<Option<rustok_product_ports::ProductStorefrontCatalogListRuntime>>()',
  'leptos_axum::extract::<rustok_api::RequestTraceParent>()',
  'context.traceparent = traceparent;',
]);
const graphql = requireMarkers(graphqlPath, [
  'selected_product_storefront_list_port(ctx)',
  'ProductStorefrontCatalogListRuntime::missing_binding',
]);
const graphqlListStart = graphql.indexOf('async fn storefront_product_catalog(');
const graphqlListEnd = graphql.indexOf('async fn storefront_product_catalog_facets(', graphqlListStart);
if (graphqlListStart < 0 || graphqlListEnd <= graphqlListStart) {
  fail(`${graphqlPath} must expose a distinct storefront catalog resolver`);
}
if (!graphql.slice(graphqlListStart, graphqlListEnd).includes('.and_then(rustok_api::extract_traceparent)')) {
  fail(`${graphqlPath} must forward only the validated traceparent for the bound list`);
}
for (const [relative, source] of [
  [nativePath, native],
  [graphqlPath, graphql.slice(graphqlListStart, graphqlListEnd)],
]) {
  const rootReads = [...source.matchAll(/\.list_filtered_published_products\s*\(/g)];
  if (rootReads.length !== 1) {
    fail(`${relative} must dispatch exactly one bound list call; found ${rootReads.length}`);
  }
  for (const forbidden of [
    'product_read_port(&scope)',
    'detached_product_catalog_read_runtime',
    '::in_process',
    'rustok_index',
    'IndexQueryPort',
    'SharedIndexQueryRuntime',
    'ProductStorefrontIndex',
    'classify_product_storefront_index_serving_budget',
    'execute_localized_query',
    'execute_after_owner',
    'project_product_storefront_index_page',
  ]) {
    if (source.includes(forbidden)) {
      fail(`${relative} must not mount Index comparison; found ${forbidden}`);
    }
  }
}

const directPath = 'crates/modules/rustok-distribution/src/product_index/storefront_query_graph_direct.rs';
const direct = requireMarkers(directPath, [
  'owner: selected.read_port()',
  'DirectQueryPlan::within(LIST_FILTERED_PUBLISHED_PRODUCTS_OPERATION, budget)',
  '.list_filtered_published_products(context, request)',
]);
const directImpl = direct.split('#[cfg(test)]')[0];
if ([...directImpl.matchAll(/\.list_filtered_published_products\s*\(/g)].length !== 1 ||
    /(?:SharedIndexQueryRuntime|IndexQueryPort|::in_process|execute_localized_query)/.test(directImpl)) {
  fail(`${directPath} must use one selected owner call, without a second root or local provider`);
}
requireMarkers('apps/server/src/services/commerce_provider_runtime.rs', [
  'compose_product_storefront_catalog_list(',
  'server.shared_insert(list.clone());',
  'select_product_capability(&host, server, selected, Some(list.clone()))',
  '.with_shared_value(selected_list)',
  'None::<rustok_product_ports::ProductStorefrontCatalogListRuntime>',
]);

// The separate-process evidence must exercise the mounted Direct endpoints,
// not only the legacy compatibility readers over the same Product port.
requireMarkers('apps/server/tests/product_remote_storefront_http.rs', [
  'let direct_result = verify_standalone_direct_catalog(',
  'query DirectCatalog($filter: StorefrontProductCatalogFilter) { storefrontProductCatalog(',
  'const PRODUCT_CATALOG_NATIVE_PATH: &str = "/api/fn/product/storefront/catalog-list";',
  'direct_result?;',
  '("Published", Some(category_id), Some(false), 0, false)',
  '("Published", None, Some(false), 1, false)',
  'PRODUCT_MOUNTED_STOREFRONT_LIST_FILTERS_OK',
  'let facets_result = verify_standalone_storefront_facets(',
  'storefrontProductCatalogFacets(locale:',
  'const PRODUCT_FACETS_NATIVE_PATH: &str = "/api/fn/product/storefront/catalog-facets";',
  'facets_result?;',
]);

requireMarkers('crates/modules/rustok-product/tests/flex_schema_projection.rs', [
  'verify_storefront_list_sql_cancels_under_lock(db, embedded, context.clone())',
  'verify_storefront_list_sql_cancels_under_lock(db, &remote, context.clone())',
  'product.storefront_list_sql_deadline',
  'PRODUCT_STOREFRONT_LIST_SQL_CANCELLATION_OK',
  'verify_standalone_facet_sql_deadline(target, source, &provider, tenant, &facet)',
  'PRODUCT_STOREFRONT_FACET_SQL_CANCELLATION_OK',
  'PRODUCT_STOREFRONT_FACET_TAXONOMY_OUTAGE_OK',
]);
requireMarkers('scripts/ci/run-m7-direct-postgres.sh', [
  "require_line 'PRODUCT_STOREFRONT_FACET_SQL_CANCELLATION_OK'",
  "require_line 'PRODUCT_STOREFRONT_FACET_TAXONOMY_OUTAGE_OK'",
  "require_line 'Mounted storefront list filters verified with Taxonomy available=true'",
  "require_line 'Mounted storefront list filters verified with Taxonomy available=false'",
  "require_line 'Mounted storefront facets verified with Taxonomy available=true'",
  "require_line 'Mounted storefront facets verified with Taxonomy available=false'",
]);

const distributionModulesPath = 'crates/modules/rustok-distribution/src/product_index/mod.rs';
const distributionModules = read(distributionModulesPath);
for (const module of [
  'storefront_budgeted_execution',
  'storefront_embedded_consistency',
  'storefront_projection',
  'storefront_serving_budget',
  'storefront_shadow',
  'storefront_shadow_executor',
]) {
  const testOnlyModule = new RegExp(`^#\\[cfg\\(test\\)\\]\\s*mod ${module};$`, 'm');
  if (!testOnlyModule.test(distributionModules)) {
    fail(`${distributionModulesPath} must compile ${module} only under cfg(test)`);
  }
}

requireMarkers('crates/modules/rustok-product/ports/src/catalog_query_input.rs', [
  'pub const MAX_STOREFRONT_PRODUCT_SEARCH_BYTES: usize = 1022;',
]);
requireMarkers('crates/modules/rustok-product/src/services/catalog/queries.rs', [
  'product_channel_visibility_condition(',
  'attribute_filters::load_catalog_attribute_filter_conditions(',
  'types::validate_storefront_product_search(list_query.search.as_deref())?;',
  'publication_days::eligible(&list_query)',
  'window.total()?',
  'query.clone().count(&tx).await?',
  'helpers::begin_catalog_read_snapshot(&self.db)',
  '.unwrap_or_else(|| "Untitled product".to_string())',
  'let pattern = product_title_substring_like_pattern(search);',
  "LOWER(pt.title) LIKE LOWER($2) ESCAPE '!'",
  '.checked_sub(1)',
  '.and_then(|page| page.checked_mul(per_page))',
]);
requireMarkers('crates/modules/rustok-product/ports/src/storefront_tags.rs', [
  'MAX_STOREFRONT_TAG_HYDRATION_PRODUCTS: usize = 48',
  'pub trait ProductStorefrontTagReadPort',
]);
requireMarkers('crates/modules/rustok-product/src/storefront_tag_read_port.rs', [
  '.load_product_tag_map(',
  '.visible_published_product_ids_on(',
]);

const shadowPath = 'crates/modules/rustok-distribution/src/product_index/storefront_shadow_executor.rs';
const shadow = requireMarkers(shadowPath, [
  'OwnerNativeChannelLess',
  'OwnerNativeDeepPage { offset: u64 }',
  'pub(crate) async fn execute_projected(',
  'pub(crate) async fn hydrate_projected_tags(',
  'list_filtered_published_products(',
  '.execute_localized_query(index_query)',
  '.hydrate_storefront_product_tags(',
]);
for (const forbidden of [/\btokio::time::timeout\b/, /ProductStorefrontIndexServingBudgetDecision/]) {
  if (forbidden.test(shadow)) fail(`${shadowPath} evidence executor must stay unbudgeted: ${forbidden}`);
}

const policyPath = 'crates/modules/rustok-distribution/src/product_index/storefront_serving_budget.rs';
const policy = requireMarkers(policyPath, [
  'ProductStorefrontIndexServingBudget',
  'ProductStorefrontIndexServingBudgetObservation',
  'pub(crate) remaining_ms: Option<u64>',
  'OwnerNativeMissingDeadline',
  'OwnerNativeBudgetPolicyUnavailable',
  'OwnerNativeRemainingBudgetUnavailable',
  'OwnerNativeTagHydrationUnavailable',
  'OwnerNativeInsufficientBudget',
  'ProductStorefrontIndexServingBudgetDecision::Eligible',
  'does not automatically decrease',
]);
if (policy.split('#[cfg(test)]')[0].includes('tokio::time::timeout')) {
  fail(`${policyPath} classification policy must remain separate from timeout enforcement`);
}

const budgetedPath = 'crates/modules/rustok-distribution/src/product_index/storefront_budgeted_execution.rs';
const budgeted = requireMarkers(budgetedPath, [
  'use tokio::time::timeout;',
  'pub(crate) trait ProductStorefrontIndexProjectionPhases',
  'impl ProductStorefrontIndexProjectionPhases for ProductStorefrontIndexShadowExecutor',
  'phases: Arc<dyn ProductStorefrontIndexProjectionPhases>',
  'pub(crate) struct ProductStorefrontIndexBudgetedExecution',
  'pub(crate) authoritative: StorefrontProductList',
  'pub(crate) struct ProductStorefrontIndexBudgetedProjectionExecutor',
  'pub(crate) async fn execute_after_owner(',
  'ProductStorefrontIndexServingBudgetDecision::Eligible',
  'BudgetNotEligible',
  'index_context.deadline_ms = Some(index_execution_budget_ms);',
  'Duration::from_millis(index_execution_budget_ms)',
  'self.phases.execute_projected(',
  'ProductStorefrontIndexBudgetedProjectionError::TimedOut',
  '.map(project_product_storefront_index_page);',
  'tag_context.deadline_ms = Some(tag_hydration_budget_ms);',
  'Duration::from_millis(tag_hydration_budget_ms)',
  '.hydrate_projected_tags(tag_context, fallback_locale, projected)',
  'params.fallback_locale,',
  'ProductStorefrontIndexBudgetedTagHydrationError::TimedOut',
  'compare_owner_and_index(&authoritative, projected)',
  'compare_storefront_card_payload(',
]);
if (budgeted.includes('list_filtered_published_products(')) {
  fail(`${budgetedPath} must be post-owner and must not repeat the authoritative Product read`);
}

const productIndexPath = 'crates/modules/rustok-distribution/src/product_index/product.rs';
const productIndex = requireMarkers(productIndexPath, [
  'derive_index_schema_source_event_id',
  'assert_eq!(schema.fields.len(), 15);',
  'many_field("tag_ids", IndexValueType::Uuid, true, false)',
  'many_field("sales_channel_ids", IndexValueType::Uuid, true, true)',
  'SchemaVersion::new(PRODUCT_SCHEMA_ROUTING_KEY)',
]);
for (const forbidden of ['SchemaVersion::new(3)', 'SchemaVersion::new(5)', 'localized_tag_names', 'derive_index_source_event_id(']) {
  if (productIndex.includes(forbidden)) fail(`${productIndexPath} contains forbidden Product schema marker ${forbidden}`);
}

requireMarkers('scripts/verify/verify-index-product-current-schema-promotion.mjs', [
  'Product key4 is the only current runtime contract',
  'retained tenant promotion PostgreSQL packet is source-complete',
]);
requireMarkers('scripts/verify/verify-index-product-current-schema-promotion-postgres-packet.mjs', [
  'retained Product key4 stage/replay/register_current/inactive-old-key/restart PostgreSQL packet source verified',
]);
requireMarkers('crates/modules/rustok-index/docs/m7-product-current-schema-promotion.md', [
  'Status: `local_postgres_packet_passed_admission_pending`',
  'Tenant promotion sequence',
  'Retained PostgreSQL promotion packet — source complete',
  'storage-only lower-key',
  '`PostgresSchemaRegistrationStore::register_current`',
  'Mounted Storefront remains owner-native',
]);

requireMarkers('crates/modules/rustok-distribution/src/product_index/storefront_projection.rs', [
  'TranslationNotCovered',
  'pub(crate) fn project_product_storefront_index_page(',
  'value(&projected.items[0], "tag_ids")',
]);
requireMarkers('crates/modules/rustok-distribution/src/product_index/storefront_shadow_postgres_tests.rs', [
  'SchemaVersion::new(PRODUCT_SCHEMA_ROUTING_KEY)',
  'assert_eq!(owner_c.title, "Default C");',
  'assert_eq!(projected_string(index_c, "title")?, Some("Default C"));',
]);
requireMarkers('crates/modules/rustok-distribution/tests/product_storefront_search_collation_postgres.rs', [
  'translation.title LIKE $2',
  '(translation.title COLLATE "C") LIKE $2',
]);

requireMarkers('scripts/verify/verify-index-product-storefront-serving-budget-policy.mjs', [
  'production phase seam',
]);
requireMarkers('scripts/verify/verify-index-product-storefront-budgeted-execution.mjs', [
  'production phase seam',
]);
requireMarkers('scripts/verify/verify-index-product-storefront-budgeted-execution-evidence.mjs', [
  'retained fake-phase packet covers noneligible, Index timeout/error, tag timeout, card details cancellation, phase deadlines and fast-path identity/count',
]);
requireMarkers('scripts/verify/verify-index-product-storefront-shadow-executor.mjs', [
  'implements the crate-private post-owner phase seam',
]);
requireMarkers('scripts/verify/verify-index-product-storefront-tag-hydration.mjs', [
  'Product-owned relations and Taxonomy are the only Product tag authority',
]);
requireMarkers('scripts/verify/verify-index-product-postgres-key4-fixtures.mjs', [
  'PRODUCT_SCHEMA_ROUTING_KEY: u32 = 4',
]);

requireMarkers('crates/modules/rustok-index/docs/m7-product-storefront-parity-gate.md', [
  'Status: `local_evidence_passed_serving_admission_pending`',
  'Mounted Storefront remains owner-native',
  'Serving-budget policy and timeout enforcement — source complete',
  'Deterministic timeout evidence — local execution passed',
  'Current Product key-4 promotion — isolated PostgreSQL packet passed',
  '`ProductStorefrontIndexBudgetedProjectionExecutor`',
  'The local regression covers phase enforcement',
]);
requireMarkers('crates/modules/rustok-index/docs/m7-product-storefront-serving-budget-policy.md', [
  'Status: `policy_and_timeout_enforcement_source_complete_runtime_evidence_pending`',
  '`tokio::time::timeout`',
]);
requireMarkers('crates/modules/rustok-index/docs/m7-product-storefront-budgeted-execution.md', [
  'Status: `local_timeout_evidence_passed_serving_admission_pending`',
  'Retained deterministic timeout evidence — local execution passed',
  'The retained timeout packet exercises the local adapter',
]);
requireMarkers('scripts/verify/verify-index-query-contract.mjs', [
  "'verify-index-product-current-schema-promotion.mjs'",
  "'verify-index-product-current-schema-promotion-postgres-packet.mjs'",
  "'verify-index-product-storefront-serving-budget-policy.mjs'",
  "'verify-index-product-storefront-budgeted-execution.mjs'",
  "'verify-index-product-storefront-budgeted-execution-evidence.mjs'",
]);

console.log('[verify-index-product-storefront-parity-gate] both storefront transports dispatch one bound list call and keep comparison test-only; key4 promotion PostgreSQL packet, budget policy, timeout enforcement and deterministic timeout evidence are source-complete with local evidence recorded separately from deployment admission');
