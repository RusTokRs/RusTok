#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-product-storefront-localized-query-architecture] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

const ownerQueryPath = 'crates/modules/rustok-product/src/services/catalog/queries.rs';
const ownerQuery = requireMarkers(ownerQueryPath, [
  'pub async fn list_published_products_with_query(',
  '.order_by_asc(entities::product::Column::Id)',
  '.order_by_desc(entities::product::Column::Id)',
  'let total = if let Some(prices) = &price_snapshot',
  'publication_days::eligible(&list_query)',
  'window.total()?',
  'query.clone().count(&tx).await?',
  'helpers::begin_catalog_read_snapshot(&self.db)',
  'pick_public_product_translation(items.as_slice(), locale, fallback_locale)',
  'let pattern = product_title_substring_like_pattern(search);',
  "LOWER(pt.title) LIKE LOWER($2) ESCAPE '!'",
]);
const titleSearchStart = ownerQuery.indexOf('fn product_title_search_condition(');
if (titleSearchStart < 0) fail(`${ownerQueryPath} title-search helper is missing`);
if (ownerQuery.slice(titleSearchStart).includes('pt.locale')) {
  fail(`${ownerQueryPath} title search became locale-scoped`);
}

// Keep the public projection restricted to the requested or site-default locale.
requireMarkers('crates/modules/rustok-product/src/services/catalog/helpers.rs', [
  'fn pick_public_product_translation',
  'public_translation_rows(translations, locale, site_default, |row| &row.locale);',
  'exact.or(default)',
]);

// The query contract lives in the owner ports package (published contracts);
// the transport normalization stays owner-internal.
requireMarkers('crates/modules/rustok-product/ports/src/types.rs', [
  'pub struct StorefrontProductListQuery',
  'pub search: Option<String>',
]);
requireMarkers('crates/modules/rustok-product/ports/src/catalog_query_input.rs', [
  'search: normalize_storefront_product_search(search)?,',
]);
requireMarkers('crates/modules/rustok-distribution/src/product_index/mod.rs', [
  'PRODUCT_SCHEMA_ROUTING_KEY: u32 = 4',
  'Lower keys are historical storage identities only.',
]);

requireMarkers('crates/modules/rustok-index/docs/m7-product-storefront-localized-query-architecture.md', [
  'Status: `runtime_text_pattern_identity_order_source_complete_adapter_and_evidence_pending`',
  '`identity_order_direction`',
  'entity_id DESC',
  'entity_id < cursor.entity_id',
  'Channel-less visibility',
]);
requireMarkers('crates/modules/rustok-index/docs/implementation-plan.md', [
  'Status overlay rechecked at main',
  'localized identity fold, cursor v3 and requested -> fallback projection',
  'localized PostgreSQL compiler/decoder/runtime with readiness/admission and repeatable-read page/count snapshot',
  'Channel-less owner semantics are metadata-unrestricted only',
]);

console.log('[verify-index-product-storefront-localized-query-architecture] localized runtime/text-pattern/identity-order are locked; adapter and evidence remain pending');