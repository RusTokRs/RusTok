#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-product-storefront-equivalence-postgres-packet] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    const present = marker instanceof RegExp ? marker.test(source) : source.includes(marker);
    if (!present) fail(`${relative} is missing ${marker}`);
  }
  return source;
};

const packetPath = 'crates/modules/rustok-distribution/src/product_index/storefront_shadow_postgres_tests.rs';
const packet = requireMarkers(packetPath, [
  'RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL',
  'ProductStorefrontIndexShadowExecutor',
  'embedded_relation_resolver',
  'SchemaVersion::new(PRODUCT_SCHEMA_ROUTING_KEY)',
  'materialize_postgres_index_sources',
  'materialize_postgres_index_query_runtime',
  'PostgresSchemaRegistrationStore',
  'MutationDelivery::from_event(PRODUCT_SOURCE, mutation)',
  'ProductCatalogReadRuntime::in_process',
  'Some("online".to_owned())',
  'Some(CHANNEL_ID)',
  '("%", vec![PRODUCT_A])',
  'TitleSearchOwnerNative',
  '(" needle_fr ", vec![PRODUCT_A])',
  '("_", vec![PRODUCT_A])',
  'StorefrontProductSortDirection::Desc',
  'StorefrontProductSortDirection::Asc',
  'vec![PRODUCT_C, PRODUCT_B, PRODUCT_A]',
  'assert_eq!(execution.authoritative.total, 3);',
  'assert_eq!(projected.exact_count, Some(3));',
  'assert_eq!(owner_a.title, "Requested A");',
  'assert_eq!(projected_string(index_a, "title")?, Some("Requested A"));',
  'assert_eq!(owner_b.title, "NeedleXFR");',
  'assert_eq!(projected_string(index_b, "title")?, Some("NeedleXFR"));',
  'assert_eq!(owner_c.title, "Default C");',
  'assert_eq!(projected_string(index_c, "title")?, Some("Default C"));',
  'assert_eq!(projected_string(remaining, "title")?, None);',
  'assert_eq!(projected_string(remaining, "handle")?, None);',
  'ProductStorefrontIndexPublicProjectionError::TranslationNotCovered',
  'product_storefront_localized_postgres_retains_owner_shadow_identity_and_projection_evidence',
  'product_storefront_localized_postgres_retains_literal_search_and_equal_timestamp_paging_evidence',
  'product_storefront_list_keeps_count_page_and_translations_in_one_owner_snapshot',
  'storefront_card_parity_detects_delayed_locale_and_recovers_after_refresh',
  'shape alone misses this mismatch',
  'ProductStorefrontIndexCardDifference::ProjectedField',

  'the page must not show new membership with the old count',
  'product_storefront_card_details_match_pricing_owner_for_channel_and_currency',
  'rustok_pricing::in_process_product_pricing_port',
  'assert_eq!(card.primary_image, owner.primary_image);',
  'assert_eq!(card.price_from, owner.price_from);',
  'product.storefront_card_details_scope_changed',

]);

if (packet.includes('SchemaVersion::new(3)')) {
  fail(`${packetPath} must never use historical Product routing key 3`);
}
if (packet.includes('register_current') || packet.includes('Storefront traffic')) {
  fail(`${packetPath} is evidence only and must not perform Product schema promotion or consumer cutover`);
}

requireMarkers('crates/modules/rustok-distribution/src/product_index/mod.rs', [
  '#[cfg(test)]',
  'mod storefront_shadow_postgres_tests;',
  'PRODUCT_SCHEMA_ROUTING_KEY: u32 = 4',
]);

requireMarkers('crates/modules/rustok-distribution/src/product_index/storefront_shadow_executor.rs', [
  'match (public_projected.as_ref(), details_request)',
  'request.product_ids = page.items.iter().map(|row| row.entity_id).collect();',
  '.load_storefront_product_card_details(context, request)',
  'product.storefront_card_details_identity_mismatch',
]);
requireMarkers('crates/modules/rustok-product/src/ports/catalog_read.rs', [
  'MAX_PUBLISHED_PRODUCTS_PER_PAGE',
  'begin_catalog_read_snapshot(',
  '.visible_published_product_ids_on(&tx,',
  /\.load_storefront_product_list_media\(\s*&tx,/,
  /\.load_storefront_product_list_prices\(\s*&tx,/,
]);

requireMarkers('crates/modules/rustok-distribution/src/product_index/storefront_projection.rs', [
  'compare_storefront_card_payload',
  'unique_root_field(item, field)',
  'Difference::TagsUnavailable',
  'Difference::DetailsUnavailable',
]);

requireMarkers('crates/modules/rustok-index/docs/m7-product-storefront-parity-gate.md', [
  'requested locale, then the current site default',
  'TranslationNotCovered',
  'routing key `4`',
]);

requireMarkers('crates/modules/rustok-product/src/services/catalog/helpers.rs', [
  'Some(IsolationLevel::RepeatableRead)',
  'Some(AccessMode::ReadOnly)',
]);
console.log('[verify-index-product-storefront-equivalence-postgres-packet] current-key Product owner-vs-shadow core PostgreSQL packet is source-locked; execution and EAV evidence remain maintainer gates');
