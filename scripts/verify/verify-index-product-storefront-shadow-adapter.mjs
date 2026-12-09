#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-product-storefront-shadow-adapter] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

const shadowPath = 'crates/modules/rustok-distribution/src/product_index/storefront_shadow.rs';
const shadow = requireMarkers(shadowPath, [
  'pub(crate) fn build_product_storefront_index_shadow_query(',
  'resolved_attribute_filters: Vec<ProductResolvedAttributeFilter>',
  'resolved_attribute_filters_to_index(owner, resolved_attribute_filters)?',
  'category_filter(owner.category_id, category_subtree)?',
  'root_field("primary_category_id")?',
  'CategoryResolutionMismatch',
  'group_product_attribute_filters(owner.attribute_filters.as_slice())',
  'resolved.len() != selections.len()',
  'selection.code.eq_ignore_ascii_case(resolved.code.as_str())',
  'fn product_term_expr_to_index(',
  'ProductAttributeTermExpr::Term(term)',
  'ProductAttributeTermExpr::And(children)',
  'ProductAttributeTermExpr::Or(children)',
  'ProductAttributeTermExpr::Not(child)',
  'ProductAttributeTermExpr::Never',
  'FilterExpr::Contains(',
  'root_field("attribute_terms")?',
  'FilterExpr::IsNull(field.clone(), true)',
  'FilterExpr::IsNull(field, false)',
  'let field = root_field("published_at")?;',
  'ProductStorefrontIndexShadowError::PublicChannelRequired',
  'ProductStorefrontIndexShadowError::OffsetTooDeep',
  'ProductStorefrontIndexShadowError::TitleSearchOwnerNative',
  'ProductStorefrontIndexShadowError::AttributeFilterResolutionMismatch',
  'ProductStorefrontIndexShadowError::InvalidAttributeTermPredicate',
  'ProductStatus::Active.to_string()',
  'reject_owner_title_search(owner.search.as_deref())?;',
  'LocalizedEntityQuery::new(query, Some(fallback_locale), None)',
  'StorefrontProductSortBy::PublishedAt => ["published_at", "created_at"]',
  'StorefrontProductSortBy::CreatedAt => ["created_at", "published_at"]',
  'Pagination::Offset { limit, offset }',
  'include_exact_count: true',
  '.with_localized_projection_fields([root_field("title")?, root_field("handle")?])',
  '.with_identity_order_direction(direction)',
  'SchemaVersion::new(PRODUCT_SCHEMA_ROUTING_KEY)',
]);
for (const forbidden of [
  'DatabaseConnection',
  'CatalogService::new',
  'ProductCatalogSchemaService',
  'product_attribute_options::Entity',
  'product_attribute_values::Entity',
  'execute_localized_query(',
  'FilterExpr::TextLike(',
]) {
  if (shadow.includes(forbidden)) fail(`${shadowPath} must remain a pure shadow query builder; found ${forbidden}`);
}

requireMarkers('crates/modules/rustok-product/src/catalog_schema_read_port.rs', [
  'async fn resolve_storefront_attribute_filters(',
  'async fn resolve_storefront_category_subtree(',
  'self.storefront_category_subtree(tenant_id, category_id)',
  'ProductResolvedAttributeFilter',
]);
requireMarkers('crates/modules/rustok-product/src/services/catalog_schema_service.rs', [
  'pub(crate) async fn storefront_category_subtree(',
  'super::catalog::helpers::load_category_filter_subtree(',
]);
requireMarkers('crates/modules/rustok-product/ports/src/ports.rs', [
  'pub trait ProductStorefrontCategoryReadPort',
  'async fn resolve_storefront_category_subtree(',
]);
requireMarkers('crates/modules/rustok-product/src/ports/catalog_read.rs', [
  'impl rustok_product_ports::ProductStorefrontCategoryReadPort for crate::CatalogService',
  '.storefront_category_subtree_on(',
]);
requireMarkers('crates/modules/rustok-distribution/src/product_index/storefront_shadow_executor.rs', [
  '.storefront_category_read_port()',
  '.resolve_storefront_category_subtree(scoped, root)',
  'ProductStorefrontIndexShadowProjectionError::CategoryResolution',
]);
requireMarkers('crates/modules/rustok-distribution/src/product_index/mod.rs', [
  'mod storefront_shadow;',
  'build_product_storefront_index_shadow_query',
  'ProductStorefrontIndexShadowError',
  'PRODUCT_SCHEMA_ROUTING_KEY: u32 = 4',
]);

const storefrontPath = 'crates/modules/rustok-product/storefront/src/transport/catalog_list_native.rs';
const storefront = requireMarkers(storefrontPath, [
  'list_runtime.list_filtered_published_products(',
]);
for (const forbidden of ['rustok_index', 'SharedIndexQueryRuntime', 'execute_localized_query']) {
  if (storefront.includes(forbidden)) fail(`${storefrontPath} must remain owner-native; found ${forbidden}`);
}

console.log('[verify-index-product-storefront-shadow-adapter] shadow builder consumes Product-owned category and attribute predicates and remains non-serving/fail-closed');
