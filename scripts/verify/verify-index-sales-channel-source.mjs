#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const resolve = (relative) => path.join(root, relative);
const read = (relative) => fs.readFileSync(resolve(relative), 'utf8');
const fail = (message) => {
  console.error(`[verify-index-sales-channel-source] ${message}`);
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

const channelCargo = read('crates/modules/rustok-channel/Cargo.toml');
forbidMarkers('crates/modules/rustok-channel/Cargo.toml', channelCargo, [
  'rustok-index',
  'register_index_schema_source',
]);

const channelRootPath = 'crates/modules/rustok-channel/src/module.rs';
const channelRoot = requireMarkers(channelRootPath, [
  'pub struct ChannelRuntimeSelected;',
  'fn register_runtime_extensions(',
  'extensions.insert(ChannelRuntimeSelected);',
]);
forbidMarkers(channelRootPath, channelRoot, [
  'rustok_index',
  'register_index_schema_source',
  'PostgresIndexSourceFactory',
]);
const channelEntityPath = 'crates/modules/rustok-channel/src/entities/channel.rs';
const channelEntity = requireMarkers(channelEntityPath, [
  'pub id: Uuid,',
  'pub tenant_id: Uuid,',
  'pub slug: String,',
]);
forbidMarkers(channelEntityPath, channelEntity, ['index_revision']);
requireMarkers('crates/modules/rustok-channel/tests/index_selection.rs', [
  'channel_module_publishes_only_a_typed_selection_marker_for_index_bridges',
  'assert!(extensions.contains::<ChannelRuntimeSelected>());',
  'assert!(!cargo.contains("rustok-index"));',
]);

const revisionMigrationPath =
  'crates/modules/rustok-channel/src/migrations/m20260730_000010_add_channel_index_revision.rs';
const revisionMigration = requireMarkers(revisionMigrationPath, [
  'ALTER TABLE channels',
  'ADD COLUMN index_revision BIGINT NOT NULL DEFAULT 1',
  'chk_channels_index_revision_positive',
  'OLD.index_revision = 9223372036854775807',
  'NEW.index_revision := OLD.index_revision + 1;',
  'trg_channels_bump_index_revision',
  'BEFORE UPDATE ON channels',
]);
forbidMarkers(revisionMigrationPath, revisionMigration, [
  'index_entities',
  'index_links',
  'index_jobs',
  'index_checkpoints',
]);

const tombstoneMigrationPath =
  'crates/modules/rustok-channel/src/migrations/m20260731_000011_add_channel_index_tombstones.rs';
const tombstoneMigration = requireMarkers(tombstoneMigrationPath, [
  'CREATE TABLE channel_index_tombstones',
  'PRIMARY KEY (tenant_id, channel_id)',
  'chk_channel_index_tombstones_source_version_positive',
  'rustok_channel_store_index_tombstone(',
  'rustok_channel_clear_superseded_index_tombstone(',
  'rustok_channel_seed_index_revision_from_tombstone()',
  'retained_source_version + 1',
  'trg_channels_seed_index_revision',
  'BEFORE INSERT ON channels',
  'rustok_channel_capture_index_tombstone()',
  'OLD.index_revision + 1',
  'trg_channels_capture_index_tombstone',
  'BEFORE DELETE ON channels',
  'trg_channels_clear_index_tombstone',
  'AFTER INSERT ON channels',
  'rustok_channel_move_index_tombstone()',
  'AFTER UPDATE OF id, tenant_id ON channels',
  'NEW.index_revision',
]);
forbidMarkers(tombstoneMigrationPath, tombstoneMigration, [
  'REFERENCES channels',
  'REFERENCES tenants',
  'index_entities',
  'index_links',
  'index_jobs',
  'index_checkpoints',
]);

const identityMigrationPath =
  'crates/modules/rustok-channel/src/migrations/m20260807_000012_add_channel_index_identity_generation.rs';
const identityMigration = requireMarkers(identityMigrationPath, [
  'CREATE TABLE channel_index_identity_generations',
  'tenant_id UUID PRIMARY KEY',
  'generation BIGINT NOT NULL',
  'rustok_channel_bump_index_identity_generation',
  'channel-index-identity-generation',
  'rustok_channel_track_index_identity_generation',
  'AFTER INSERT OR DELETE OR UPDATE OF id, tenant_id, slug ON channels',
  'lower(btrim(OLD.slug)) IS NOT DISTINCT FROM lower(btrim(NEW.slug))',
  'generation = previous_generation + 1',
]);
forbidMarkers(identityMigrationPath, identityMigration, [
  'is_active',
  'channel_targets',
  'channel_oauth_apps',
  'channel_resolution_policy',
  'index_entities',
  'index_links',
]);

requireMarkers('crates/modules/rustok-channel/src/migrations/mod.rs', [
  'mod m20260730_000010_add_channel_index_revision;',
  'Box::new(m20260730_000010_add_channel_index_revision::Migration)',
  'mod m20260731_000011_add_channel_index_tombstones;',
  'Box::new(m20260731_000011_add_channel_index_tombstones::Migration)',
  'mod m20260807_000012_add_channel_index_identity_generation;',
  'Box::new(m20260807_000012_add_channel_index_identity_generation::Migration)',
]);
requireMarkers('crates/modules/rustok-channel/src/migrations/m20260325_000001_create_channels.rs', [
  '.name("idx_channels_tenant_slug")',
  '.col(Channels::TenantId)',
  '.col(Channels::Slug)',
  '.unique()',
]);

const distributionRootPath = 'crates/modules/rustok-distribution/src/lib.rs';
const distributionRoot = requireMarkers(distributionRootPath, [
  'mod channel_index;',
  'register_selected_index_bridges(&mut extensions)?;',
  'channel_index::register(extensions)?;',
  'materialize_index_schema_sources(&mut extensions)?;',
]);
const bridgeCall = distributionRoot.indexOf('channel_index::register(extensions)?;');
const schemaMaterialization = distributionRoot.indexOf(
  'materialize_index_schema_sources(&mut extensions)?;',
);
if (bridgeCall < 0 || schemaMaterialization <= bridgeCall) {
  fail('SalesChannel bridge must register before immutable schema materialization');
}
if (distributionRoot.includes('#[cfg(feature = "mod-product")]\nmod channel_index;')) {
  fail('SalesChannel bridge must not be gated by the Product feature');
}

const hostPath = 'crates/modules/rustok-distribution/src/channel_index.rs';
const sourcePath = 'crates/modules/rustok-distribution/src/channel_index/source.rs';
requireMarkers('crates/modules/rustok-channel/ports/src/postgres_projection.rs', [
  'sales_channel_index_union AS (',
  'FALSE AS is_deleted',
  'TRUE AS is_deleted',
  'FROM channels c',
  'FROM channel_index_tombstones tombstone',
  'COUNT(*) OVER (',
  'PARTITION BY row.tenant_id, row.channel_id',
  'row.identity_count',
]);
const host = requireMarkers(hostPath, [
  'mod source;',
  'SALES_CHANNEL_INDEX_SOURCE: &str = "sales-channel-postgres-primary"',
  'extensions.contains::<rustok_channel::ChannelRuntimeSelected>()',
  'register_index_schema_source(extensions, "channel", schema)',
  'register_postgres_index_source_factory(',
  'impl PostgresIndexSourceFactory for SalesChannelPostgresIndexSourceFactory',
  'selected_sales_channel_bridge_skips_partial_registry_without_channel_module',
  'selected_sales_channel_bridge_registers_schema_and_factory',
]);
const source = requireMarkers(sourcePath, [
  'use rustok_channel_ports::postgres_projection::{SALES_CHANNEL_ROW_SELECT, SALES_CHANNEL_ROWS_CTE};',
  'use rustok_index_ports::{',
  'SALES_CHANNEL_EVENT_DOMAIN: &str = "rustok-channel.sales-channel-replay-v1"',
  'SALES_CHANNEL_ROWS_CTE',
  'entity: EntityName::new("sales_channel")?',
  'locale_mode: LocaleMode::None',
  'field("id", IndexValueType::Uuid, true, true)?',
  'field("slug", IndexValueType::String, true, true)?',
  'field("is_active", IndexValueType::Boolean, true, true)?',
  'impl IndexSource for SalesChannelPostgresIndexSource',
  'row.channel_id > $2',
  'ORDER BY row.channel_id ASC',
  'request.limit().saturating_add(1)',
  'WITH requested(channel_id) AS (VALUES {})',
  'JOIN requested requested_key ON requested_key.channel_id = row.channel_id',
  'sales_channel_index_locale_forbidden',
  'identity_count != 1',
  'enum SalesChannelRowState',
  'SalesChannelRowState::Deleted',
  'IndexMutation::Delete',
  'derive_index_source_event_id(',
  'locale: None',
  'links: Vec::new()',
  '#[serde(deny_unknown_fields)]',
  'assert_eq!(schema.fields.len(), 6);',
  'selected_sales_channel_schema_is_nonlocalized_and_link_free',
  'selected_sales_channel_cursor_rejects_nil_and_unknown_fields',
  'selected_sales_channel_tombstone_emits_delete_with_stable_identity',
]);
const forbiddenAdapterMarkers = [
  'c.settings',
  'IndexLink',
  'IndexLinkValue',
  'LocaleKey',
  'ORDER BY row.index_revision',
  '(row.index_revision, row.channel_id)',
  'SELECT *',
  'index_entities',
  'index_links',
  'index_jobs',
  'index_checkpoints',
  'tokio::spawn',
  'tokio::time::sleep',
  'loop {',
  'rustok_product',
  'rustok_search',
];
forbidMarkers(hostPath, host, forbiddenAdapterMarkers);
forbidMarkers(sourcePath, source, [
  ...forbiddenAdapterMarkers,
  'rustok_index::',
  'PostgresIndexSourceFactory',
  'register_index_source(',
  'PostgresMutationStore',
]);

requireMarkers('crates/modules/rustok-distribution/tests/channel_index.rs', [
  'selected_channel_bridge_publishes_schema_and_source_factory',
  'EntityName::new("sales_channel")',
  'factory.owner_module() == "channel"',
  'factory.factory_name() == "sales-channel-postgres-primary"',
]);

requireMarkers('crates/modules/rustok-distribution/tests/sales_channel_index_events_postgres.rs', [
  '.chain(OutboxModule.migrations())',
  'SysEventStatus::Pending',
  'event.next_attempt_at.is_some()',
  'assert_eq!(inbox_count(&db).await?, 0);',
  'drop(relay);',
  'SysEventStatus::Dispatched',
  'assert_eq!(event.payload, original.payload);',
  'assert_eq!(versions, [5, 6]);',
  'assert_eq!(inbox_count(&db).await?, before_retry + 1);',
]);

requireMarkers('crates/modules/rustok-channel/README.md', [
  '`channels.index_revision`',
  '`channel_index_tombstones`',
  '`channel_index_identity_generations`',
  '`ChannelRuntimeSelected`',
  '`rustok-channel::sales_channel@1`',
  'stable `channel_id` ordering',
  'retained hard-delete mutations',
  'tenant identity generation',
  'has no Rust\n  dependency on Index',
]);
requireMarkers('crates/modules/rustok-index/docs/m7-sales-channel-source.md', [
  'Status: `source_complete_owner_execution_pending`',
  '`rustok-channel::sales_channel@1`',
  '`id: uuid`',
  'future link schemas can target stable Channel UUID identity',
  'stable `channel_id` UUID order',
  '`index_revision` is the mutation `source_version`; it is not the scan cursor.',
  'The schema itself is link-free.',
  '`channel_index_tombstones`',
  '`IndexMutation::Delete`',
  'A count other than one is a permanent source-contract failure',
  'Runtime capability presence does not establish persisted schema readiness.',
  'maintainer-run',
]);
requireMarkers('scripts/verify/verify-index-query-contract.mjs', [
  "'verify-index-sales-channel-source.mjs'",
  "'verify-index-product-channel-relation-freshness.mjs'",
]);

console.log('[verify-index-sales-channel-source] OK');
