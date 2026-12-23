#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-product-storefront-attribute-filter-terms] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

const contract = requireMarkers('crates/modules/rustok-product/ports/src/storefront_filters.rs', [
  'pub enum ProductAttributeTermExpr',
  'Term(String)',
  'And(Vec<ProductAttributeTermExpr>)',
  'Or(Vec<ProductAttributeTermExpr>)',
  'Not(Box<ProductAttributeTermExpr>)',
  'Never',
  'pub struct ProductResolvedAttributeFilter',
  'pub struct ProductStorefrontAttributeFilterResolutionRequest',
  'pub trait ProductStorefrontAttributeFilterReadPort',
  'async fn resolve_storefront_attribute_filters(',
  'MAX_ATTRIBUTE_FILTER_ENTRIES',
  'MAX_ATTRIBUTE_FILTER_CODE_LENGTH',
  'MAX_ATTRIBUTE_FILTER_VALUE_LENGTH',
]);
const terms = requireMarkers('crates/modules/rustok-product/src/services/catalog_attribute_terms.rs', [
  'pub(crate) fn parse_product_attribute_filter_value(',
  '"true" | "1"',
  '"false" | "0"',
  'NaiveDate::parse_from_str(raw_value, "%Y-%m-%d")',
  'DateTime::parse_from_rfc3339(raw_value)',
  'value.normalize().to_string()',
  'value.timestamp_micros().to_string()',
  'product_attribute_localized_text_expr(',
  'ProductAttributeTermExpr::Not(Box::new(requested_present))',
  'normalize_locale_tag(trimmed)',
]);
if ([contract, terms].some((source) => source.includes('rustok_index'))) {
  fail('Product-owned canonical term contract must not depend on rustok-index');
}

requireMarkers('crates/modules/rustok-product/ports/src/types.rs', [
  'pub struct ProductAttributeFilter {',
]);

requireMarkers('crates/modules/rustok-product/src/services/catalog/types.rs', [
  'pub(crate) fn validate_product_attribute_filters(',
  'MAX_ATTRIBUTE_FILTERS',
  'MAX_ATTRIBUTE_FILTER_CODE_LENGTH',
  'MAX_ATTRIBUTE_FILTER_VALUE_LENGTH',
  'selection.code.eq_ignore_ascii_case(filter.code.as_str())',
]);

requireMarkers('crates/modules/rustok-product/src/services/catalog_schema_service/attributes.rs', [
  'pub async fn resolve_storefront_attribute_filter_terms(',
  'validate_product_attribute_filters(filters)?;',
  'archived_at IS NULL',
  'is_filterable = TRUE',
  "scope IN ('product', 'both')",
  'LOWER(code) IN',
  'parse_product_attribute_filter_value(',
  'product_attribute_localized_text_expr(',
  'load_active_option_id(db, tenant_id, definition.id, raw_value.as_str())',
  'Uuid::parse_str(selector)',
  'Ok(id) => ("o.id", id.into())',
  'Err(_) => ("o.code", selector.to_owned().into())',
  'Ok(id) if id.is_nil() => return Ok(None)',
  'AND o.archived_at IS NULL',
  'AND a.archived_at IS NULL',
  'AND {column} = {selector_placeholder}',
  'AND o.attribute_id = {attribute}',
  'return Ok(ProductAttributeTermExpr::Never);',
]);

requireMarkers('crates/modules/rustok-product/src/services/catalog/attribute_filters.rs', [
  'validate_product_attribute_filters(filters)?;',
  'group_product_attribute_filters(filters)',
  'selection.code.to_ascii_lowercase()',
  'parse_product_attribute_filter_value(',
  'ProductAttributeFilterValue::Boolean(value)',
  'ProductAttributeFilterValue::Option(value)',
]);

requireMarkers('crates/modules/rustok-product/ports/src/schema.rs', [
  'async fn resolve_storefront_attribute_filters(',
  '"product.storefront_attribute_filter_resolution_unavailable"',
]);
requireMarkers('crates/modules/rustok-product/src/catalog_schema_read_port.rs', [
  '.resolve_storefront_attribute_filter_terms_before(',
  'context.locale.as_str()',
  'request.fallback_locale.as_str()',
]);

requireMarkers('crates/modules/rustok-product/src/index_projection.rs', [
  'PRODUCT_ATTRIBUTE_TERMS_CTE',
  "value.attribute_id::text || '|localized_text|'",
  "value.attribute_id::text || '|option||'",
]);
const distribution = requireMarkers('crates/modules/rustok-distribution/src/product_index/attribute_terms.rs', [
  'pub(crate) use rustok_product::ProductAttributeTermError;',
  'rustok_product::product_attribute_text_term(',
  'rustok_product::product_attribute_localized_text_term(',
  'rustok_product::product_attribute_option_term(',
]);
if (distribution.includes('fn product_attribute_term(')) {
  fail('distribution must not own a second Rust canonical Product term encoder');
}

console.log('[verify-product-storefront-attribute-filter-terms] Product owns Storefront filter parsing/term identity; port remains optional and distribution delegates Rust term grammar');
