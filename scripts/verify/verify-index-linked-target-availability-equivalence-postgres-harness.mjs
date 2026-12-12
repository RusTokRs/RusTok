#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-linked-target-availability-equivalence-postgres-harness] ${message}`);
  process.exit(1);
};
const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) fail(`${relative} is missing ${marker}`);
  }
  return source;
};
const forbidMarkers = (relative, source, markers) => {
  for (const marker of markers) {
    if (source.includes(marker)) fail(`${relative} contains forbidden marker ${marker}`);
  }
};

const harnessPath = 'crates/modules/rustok-distribution/tests/product_linked_target_availability_equivalence_postgres.rs';
const harness = requireMarkers(harnessPath, [
  '#![cfg(feature = "mod-product")]',
  'linked_target_availability_preserves_filter_order_count_and_runtime_restart_parity',
  'localized_m8_scope_uses_current_owner_links_in_a_query_only_runtime',
  'pricing_base_prices_sort_only_matching_variants_in_a_frozen_index',
  'pricing_base_revision_survives_concurrent_writes_rollback_and_price_deletion',
  'pricing_pending_refresh_cannot_acknowledge_a_newer_revision',
  'pricing_snapshot_applies_and_deletes_only_the_selected_price_scope',
  'pricing_discovers_pending_work_through_the_tenant_product_scan',
  'pricing_processes_exact_discovered_live_and_deleted_revisions',
  'pricing_refresh_refuses_unbound_wrong_and_shadow_index_storage',
  'pricing_sweep_is_opt_in_and_resumes_a_leased_cursor',
  'refresh_pending_base_price_index_batch(',
  'injected EUR Index failure',
  'replace_price_configuration',
  'read_storefront_variant_base_prices(',
  'CursorCodec::decode_scoped_for_query(&token, &query, &registry)',
  'LocalizedEntityQuery::new(',
  'FilterExpr::AnyLinked {',
  'zz-unmatched-sku',
  'let mut unscoped = request.clone();',
  'rustok_channel::migrations::migrations()',
  'rustok_product::migrations::migrations()',
  'IndexModule.migrations()',
  '.register(IndexModule)',
  '.register(rustok_channel::ChannelModule)',
  '.register(rustok_product::ProductModule)',
  'PostgresSchemaRegistrationStore::new',
  'materialize_postgres_index_sources',
  'materialize_index_source_registry',
  'materialize_postgres_index_query_runtime',
  'PostgresMutationStore::new',
  'ModuleWorkRegistrations',
  'scheduler.run_once().await?',
  'PRODUCT_VARIANT_SOURCE: &str = "product-variant-postgres-primary"',
  'SALES_CHANNEL_SOURCE: &str = "sales-channel-postgres-primary"',
  'FilterExpr::In(',
  'direction: OrderDirection::MinAsc',
  'LinkName::new("variants")',
  'LinkName::new("sales_channels")',
  'update_variant_a_sku(&database.writer).await?',
  'variant_a_current > variant_a_materialized',
  'variant_stale_match_query()',
  'variant_current_match_query()',
  'let restarted_query = database.fresh_query_runtime().await?',
  'assert!(!extensions.contains::<SharedIndexSourceRegistry>());',
  'let combined = combined_link_query()?',
  'assert_eq!(page, runtime.query.execute_query(combined).await?);',
  'update_channel_a_name(&database.writer).await?',
  'generation_after_name_update, generation_before_name_update',
  'channel_a_current > channel_a_materialized',
  'channel_stale_match_query()',
  'channel_current_match_query()',
  'assert_link_filter_cursor(',
  'assert_combined_link_offsets(',
  'assert_product_channel_change(',
  "'{channel_visibility,allowed_channel_slugs}'",
  'run_scheduler_until_idle(&runtime.scheduler, 12).await? > 0',
  'live_variant_revision(&database.writer, VARIANT_A_ID).await?',
  'direction: OrderDirection::MaxDesc',
  'offset: offset as u64',
  '&[PRODUCT_B_ID, PRODUCT_A_ID]',
  'Pagination::Cursor { first: 1, after }',
  'assert_eq!(page.next_cursor.is_some(), has_more)',
  'assert_ids_unordered(',
  'assert_ids_ordered(',
  '&[PRODUCT_B_ID]',
  '&[PRODUCT_A_ID, PRODUCT_B_ID]',
]);
forbidMarkers(harnessPath, harness, [
  'tokio::spawn',
  'loop {',
  'CREATE TABLE index_entities',
  'CREATE TABLE index_links',
  'PostgresQueryEntityAdmission::new',
  'register_postgres_index_query_link_target_availability',
]);

requireMarkers('crates/modules/rustok-product/src/migrations/m20260730_000002_add_product_variant_index_revision.rs', [
  'BEFORE UPDATE ON product_variants',
  'NEW.index_revision := OLD.index_revision + 1',
]);
requireMarkers('crates/modules/rustok-product/src/migrations/m20260731_000003_bump_product_index_revision_for_variant_membership.rs', [
  'AFTER UPDATE OF id, tenant_id, product_id ON product_variants',
  'OLD.id IS NOT DISTINCT FROM NEW.id',
]);
requireMarkers('crates/modules/rustok-channel/src/migrations/m20260730_000010_add_channel_index_revision.rs', [
  'BEFORE UPDATE ON channels',
  'NEW.index_revision := OLD.index_revision + 1',
]);
requireMarkers('crates/modules/rustok-channel/src/migrations/m20260807_000012_add_channel_index_identity_generation.rs', [
  'AFTER INSERT OR DELETE OR UPDATE OF id, tenant_id, slug ON channels',
]);
requireMarkers('crates/modules/rustok-index/src/infrastructure/postgres/query_admission.rs', [
  '.referenced_paths()',
  'let children = require_requested_link_targets_predicate(',
  'compiled.rewrite_sql_atomically(|sql| apply_root_predicate(sql, &predicate, owner))',
  'failed_link_admission_preserves_compiled_sql',
  '{link}.source_version = {root}.source_version',
  'owner_dispatch_for_alias(owner_rules, &target)',
]);

console.log('[verify-index-linked-target-availability-equivalence-postgres-harness] source-ready equivalence packet verified');
