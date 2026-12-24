#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { containsMarker } from './lib/source-text.mjs';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');

const modules = read('modules.toml');
const productManifest = read('crates/modules/rustok-product/rustok-module.toml');
const inventoryManifest = read('crates/modules/rustok-inventory/rustok-module.toml');
const pricingManifest = read('crates/modules/rustok-pricing/rustok-module.toml');
const productCargo = read('crates/modules/rustok-product/Cargo.toml');
const productRuntime =
  read('crates/modules/rustok-product/src/lib.rs') +
  read('crates/modules/rustok-product/src/module.rs');
const catalog = read('crates/modules/rustok-product/src/services/catalog.rs');
const commands = read('crates/modules/rustok-product/src/services/catalog/commands.rs');
const inventoryPort = read('crates/modules/rustok-product/ports/src/inventory_lifecycle.rs');
const inventoryAdapter = read('crates/modules/rustok-inventory/src/product_inventory_port.rs');
const inventoryBootstrap = read('crates/modules/rustok-inventory/src/services/bootstrap.rs');
const pricingPort = read('crates/modules/rustok-product/ports/src/pricing_lifecycle.rs');
const pricingReferenceOwner = read('crates/modules/rustok-product/src/variant_pricing_reference_port.rs');
const pricingAdapter = read('crates/modules/rustok-pricing/src/integrations/product_pricing_port.rs');
const pricingIndex = read('crates/modules/rustok-pricing/src/index_projection.rs');
const distributionPriceLinkPlan = read('crates/modules/rustok-distribution/src/pricing_index/link_plan.rs');
const distributionPriceLinkProjection = read('crates/modules/rustok-distribution/src/pricing_index/link_projection.rs');

const pricingCommands = read('crates/modules/rustok-pricing/src/services/pricing/commands.rs');
const pricingScope = read('crates/modules/rustok-pricing/src/services/pricing/scope.rs');
const pricingService = read('crates/modules/rustok-pricing/src/services/pricing/mod.rs');
const pricingWritePort = read('crates/modules/rustok-pricing/src/ports/write.rs');
const productReadRuntime = read('crates/modules/rustok-product/src/runtime.rs');

const manifestCorequisites = read('apps/server/src/modules/manifest/corequisites.rs');
const manifestManager = read('apps/server/src/modules/manifest/mod.rs');
const tenantLifecycle = read('apps/server/src/services/module_lifecycle.rs');
const effectivePolicy = read('apps/server/src/services/effective_module_policy.rs');
const ownerPolicy = read('crates/modules/rustok-modules/src/policy.rs');
const lifecycleWriter = read('crates/modules/rustok-modules/src/lifecycle_writer.rs');
const lifecycleExecutor = read('crates/modules/rustok-modules/src/executor.rs');
const recovery = read('crates/modules/rustok-modules/src/recovery.rs');
const recoveryMigration = read(
  'crates/modules/rustok-modules/src/migrations/m20260808_000075_create_module_operation_override_states.rs',
);
const ownerMigrations = read(
  'crates/modules/rustok-modules/src/migrations/mod.rs',
);
const runbook = read('apps/server/docs/module-lifecycle-retry-compensation-runbook.md');
const note = read('crates/modules/rustok-product/docs/product-lifecycle-collaboration.md');
const evidence = JSON.parse(
  read('crates/modules/rustok-product/contracts/evidence/product-lifecycle-collaboration-source.json'),
);

const failures = [];
const requireText = (source, value, label) => {
  if (!containsMarker(source, value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const between = (source, start, end, label) => {
  const startIndex = source.indexOf(start);
  const endIndex = source.indexOf(end, startIndex + start.length);
  if (startIndex < 0 || endIndex < 0) {
    failures.push(`${label}: unable to isolate source block`);
    return '';
  }
  return source.slice(startIndex, endIndex);
};

const productModuleEntry = between(modules, 'product = {', '\nprofiles = {', 'root Product module entry');
const pricingModuleEntry = between(modules, 'pricing = {', '\ninventory = {', 'root Pricing module entry');
const inventoryModuleEntry = between(modules, 'inventory = {', '\norder = {', 'root Inventory module entry');
const defaultEnabled = modules.slice(modules.indexOf('[settings]'));
const productDependencySection = between(
  productManifest,
  '[dependencies]',
  '\n[co_requisites]',
  'Product package dependency section',
);
const productCoRequisiteSection = between(
  productManifest,
  '[co_requisites]',
  '\n[provides.admin_ui]',
  'Product package co-requisite section',
);
const inventoryDependencySection = between(
  inventoryManifest,
  '[dependencies]',
  '\n[crate]',
  'Inventory package dependency section',
);
const pricingDependencySection = between(
  pricingManifest,
  '[dependencies]',
  '\n[crate]',
  'Pricing package dependency section',
);
const installBuiltinBlock = between(
  manifestManager,
  'pub fn install_builtin_module(',
  '\n    pub fn uninstall_module(',
  'builtin install block',
);
const registryValidationBlock = between(
  manifestManager,
  'pub fn validate_with_registry(',
  '\n}\n\npub fn validate_registry_vs_manifest',
  'registry validation block',
);
const startupValidationBlock = manifestManager.slice(
  manifestManager.indexOf('pub fn validate_registry_vs_manifest'),
);
const compensationBlock = between(
  lifecycleWriter,
  'pub async fn compensate_failed_operation(',
  '\n    pub async fn update_static_normalized_settings(',
  'owner compensation block',
);

for (const [source, value, label] of [
  [productModuleEntry, 'depends_on = ["taxonomy"]', 'root Product dependency'],
  [pricingModuleEntry, 'depends_on = ["product", "region"]', 'root Pricing dependency'],
  [inventoryModuleEntry, /depends_on\s*=\s*\[[^\]]*"product"[^\]]*\]/, 'root Inventory dependency'],
  [defaultEnabled, '"product"', 'default Product activation'],
  [defaultEnabled, '"pricing"', 'default Pricing activation'],
  [defaultEnabled, '"inventory"', 'default Inventory activation'],
  [productDependencySection, 'taxonomy = { version_req = ">=0.1.0" }', 'Product Taxonomy dependency'],
  [productCoRequisiteSection, 'inventory = { version_req = ">=0.1.0" }', 'Product Inventory co-requisite'],
  [productCoRequisiteSection, 'pricing = { version_req = ">=0.1.0" }', 'Product Pricing co-requisite'],
  [inventoryDependencySection, 'product = { version_req = ">=0.1.0" }', 'Inventory Product dependency'],
  [pricingDependencySection, 'product = { version_req = ">=0.1.0" }', 'Pricing Product dependency'],
  [productRuntime, '&["taxonomy"]', 'Product runtime dependency'],
  [inventoryPort, 'pub trait ProductInventoryPort: Send + Sync', 'Product inventory port contract'],
  [inventoryAdapter, 'impl ProductInventoryPort for', 'Inventory adapter port implementation'],
  [catalog, 'pub fn with_pricing_port(', 'Product pricing port configuration'],
  [pricingPort, 'pub trait ProductPricingPort: Send + Sync', 'Product pricing port contract'],
  [pricingAdapter, 'impl ProductPricingPort for PricingProductPricingPortAdapter', 'Pricing adapter port implementation'],
  [pricingPort, 'pub trait ProductVariantPricingReferencePort: Send + Sync', 'selected Product SKU proof contract'],
  [pricingReferenceOwner, 'catalog_references::lock_variant_reference_in_tx(', 'Product owner lock'],
  [pricingReferenceOwner, 'catalog_references::verify_variant_with_parent_in_conn(', 'Product parent proof'],
  [pricingAdapter, 'self.product_reference()?', 'selected Pricing Product proof'],
  [pricingAdapter, 'self.prove_variant_parents(', 'Pricing exact scope proof'],
  [pricingIndex, "product_live_variant_identities: &'static str", 'trusted native composition supplies Product-owned projection'],
  [pricingIndex, 'JOIN ({product_live_variant_identities}) AS sku', 'Product proof remains in the same baseline SQL statement'],
  [pricingIndex, 'FOR SHARE OF sku, channel NOWAIT', 'preserve Product and Channel lock fence'],
  [distributionPriceLinkPlan, /provision_base_price_baselines\(\s*&tx,\s*snapshot,\s*POSTGRES_LIVE_VARIANT_IDENTITIES,?\s*\)/, 'Distribution selects Product source for link plan'],
  [distributionPriceLinkProjection, /provision_base_price_baselines\(\s*&tx,\s*snapshot,\s*POSTGRES_LIVE_VARIANT_IDENTITIES,?\s*\)/, 'Distribution selects Product source for projection'],

  [pricingPort, 'pub trait ProductCatalogPriceRevisionPort: Send + Sync', 'portable Product price revision participant'],
  [pricingReferenceOwner, 'catalog_references::record_catalog_base_price_change_in_tx(', 'Product-owned price revision and refresh cause'],
  [productReadRuntime, /\.with_catalog_price_revision_port\(\s*crate::in_process_product_catalog_price_revision_port\(\),?\s*\)/, 'embedded selected revision participant'],
  [pricingService, 'pub(crate) fn require_product_write_capabilities(', 'explicit selected write capability admission'],
  [pricingWritePort, 'if let Err(capability) = self.require_product_write_capabilities()', 'fresh port write admission; exact receipt observation may replay'],
  [pricingWritePort, 'idempotency::observe_receipt(', 'missing live Product capability admits no new mutation'],
  [pricingCommands, 'self.require_product_write_service_capabilities()?;', 'native selected write capability before SKU lock'],
  [pricingScope, '.lock_variant_for_pricing_in_tx(txn, tenant_id, variant_id)', 'direct selected SKU lock'],
  [pricingScope, 'validate_pricing_variant_reference(&reference, tenant_id, variant_id)?;', 'direct exact SKU lock proof'],
  [pricingCommands, '.read_variant_parents_in_tx(txn, tenant_id, &[variant_id])', 'selected native SKU read proof'],
  [pricingCommands, '.record_base_price_change_in_tx(txn, change)', 'selected revision participant uses caller transaction'],
  [pricingCommands, 'if is_catalog_price { last_catalog_price_event = Some(price_event_id); }', 'revision references last unscoped event'],
  [pricingCommands, 'if let Some(price_event_id) = last_catalog_price_event { self.record_catalog_price_revision(', 'one revision for admitted batch'],

  [commands, '.bootstrap_variants_in_tx(', 'initial inventory bootstrap collaboration'],
  [commands, '.create_initial_prices_in_tx(&txn, tenant_id, actor_id, initial_prices)', 'tenant-scoped initial price collaboration'],
  [commands, '.delete_records_for_variants_in_tx(', 'inventory cleanup collaboration'],
  [commands, '.delete_prices_for_variants_in_tx(&txn, tenant_id, &variant_ids)', 'tenant-scoped product price cleanup'],
  [commands, '.delete_prices_for_variants_in_tx(&txn, tenant_id, &[variant_id])', 'tenant-scoped variant price cleanup'],
  [commands, /\.replace_catalog_base_prices_in_tx\(\s*&txn,\s*tenant_id,\s*actor_id,\s*variant_id,\s*initial_prices,?\s*\)/, 'tenant-scoped variant price replacement'],
  [inventoryBootstrap, 'Owner-owned, transaction-aware inventory bootstrap operations.', 'Inventory owner contract'],

  [manifestCorequisites, 'pub(crate) fn module_policy_corequisites', 'owner co-requisite input entrypoint'],
  [manifestCorequisites, 'pub(super) fn validate_default_corequisite_selection', 'deployment selection preflight'],
  [manifestCorequisites, 'module.ordinary_dependencies.contains(co_requisite)', 'dependency/co-requisite separation'],
  [manifestManager, 'pub fn validate_deployment_selection(', 'manifest deployment selection API'],
  [startupValidationBlock, '.and_then(|_| ManifestManager::validate_deployment_selection(&manifest))', 'startup co-requisite preflight'],
  [registryValidationBlock, 'dependencies: resolved_spec.depends_on.iter().cloned().collect()', 'ordinary registry dependency source'],
  [installBuiltinBlock, 'Self::validate(&candidate)?; *manifest = candidate;', 'ordinary install validates candidate before publishing'],

  [ownerPolicy, 'pub struct ModuleEffectivePolicyCoRequisite', 'owner co-requisite input'],
  [ownerPolicy, 'CoRequisiteUnavailable { module_slug: String }', 'owner unavailable denial'],
  [ownerPolicy, 'CoRequisiteVersionMismatch { module_slug: String }', 'owner version denial'],
  [ownerPolicy, 'contract: "rustok.module_effective_policy.v3"', 'effective policy v3 identity'],
  [ownerPolicy, 'normalize_corequisites(self.catalog, self.co_requisites)', 'owner co-requisite normalization'],
  [lifecycleWriter, 'ordering_policy_from_overrides', 'ordinary ordering projection'],
  [lifecycleExecutor, '&request.ordering_enabled_modules', 'ordinary toggle validation input'],
  [effectivePolicy, '.with_corequisites(co_requisites)', 'effective-policy owner binding'],
  [effectivePolicy, '.cache_identity(tenant_id)', 'canonical cache identity'],

  [recovery, 'pub override_state_recorded: bool', 'recorded selected-intent marker'],
  [recovery, 'pub previous_override_enabled: Option<bool>', 'nullable override predecessor'],
  [recovery, 'pub requested_override_enabled: Option<bool>', 'nullable override target'],
  [recovery, 'FROM module_operation_override_states', 'selected-intent recovery read'],
  [recovery, 'INSERT INTO module_operation_override_states', 'selected-intent recovery write'],
  [recovery, 'selected_intent_state_unavailable', 'legacy recovery fail-closed reason'],
  [recovery, 'read_tenant_override_enabled(db, plan.tenant_id, &plan.module_slug)', 'retry rereads persisted override under the claim'],
  [recovery, 'current_override_enabled != plan.requested_override_enabled', 'retry exact override state match'],
  [recovery.replace(/\s+/g, ''), 'plan.previous_override_enabled,plan.requested_override_enabled', 'retry predecessor retention'],
  [recovery, 'TenantModuleStateStore::clear(db, tenant_id, module_slug)', 'inherited override restoration'],
  [lifecycleExecutor, 'pub previous_override_enabled: Option<bool>', 'executor exact override predecessor'],
  [lifecycleExecutor, 'pub requested_override_enabled: Option<bool>', 'executor exact override target'],
  [lifecycleExecutor, 'record_operation_override_state(', 'executor recovery-state retention'],
  [lifecycleExecutor, 'apply_tenant_override_enabled(', 'executor tri-state persistence'],
  [lifecycleWriter, 'Some(command.enabled),', 'normal toggle explicit override target'],
  [lifecycleWriter, 'None => next_overrides.retain(|value| value.module_slug != module_slug)', 'policy inherited override projection'],
  [compensationBlock, 'let reverse_enabled = !plan.requested_enabled;', 'inverse compensation lifecycle direction'],
  [compensationBlock, 'plan.previous_override_enabled', 'exact compensation target'],
  [compensationBlock, 'current_override_enabled != plan.requested_override_enabled', 'compensation exact current-state match'],
  [tenantLifecycle, 'explicit module toggle did not persist a tenant override row', 'normal explicit-row server assertion'],
  [tenantLifecycle, 'enabled,\n            settings: result.settings,', 'explicit compensation response state'],
  [tenantLifecycle, 'None => (policy.contains(&module_slug), result.settings)', 'inherited compensation availability fallback'],

  [recoveryMigration, 'module_operation_override_states', 'recovery side-table migration'],
  [recoveryMigration, 'PreviousOverrideEnabled', 'nullable predecessor migration column'],
  [recoveryMigration, 'RequestedOverrideEnabled', 'nullable target migration column'],
  [recoveryMigration, 'ForeignKeyAction::Cascade', 'recovery side-table operation ownership'],
  [ownerMigrations, 'mod m20260808_000075_create_module_operation_override_states;', 'migration module registration'],
  [ownerMigrations, 'Box::new(m20260808_000075_create_module_operation_override_states::Migration)', 'migration execution registration'],

  [runbook, '`inherit`', 'operational inherited-state contract'],
  [runbook, 'selected_intent_state_unavailable', 'operational legacy fail-closed contract'],
  [runbook, 'Do **not** use `previous_effective_enabled` as the compensation target.', 'operational availability/predecessor separation'],
  [note, 'staged lifecycle recovery source-complete', 'focused note status'],
  [note, '`module_operation_override_states`', 'focused recovery evidence'],
  [note, '`previous_effective_enabled` remains in the journal as historical availability evidence', 'focused legacy fact role'],
]) requireText(source, value, label);

for (const [source, value, label] of [
  [productModuleEntry, '"inventory"', 'cyclic Product-to-Inventory root dependency'],
  [productModuleEntry, '"pricing"', 'cyclic Product-to-Pricing root dependency'],
  [productDependencySection, 'inventory =', 'cyclic Product package Inventory dependency'],
  [productDependencySection, 'pricing =', 'cyclic Product package Pricing dependency'],
  [productRuntime, '"inventory"', 'cyclic Product runtime Inventory dependency'],
  [productRuntime, '"pricing"', 'cyclic Product runtime Pricing dependency'],
  [installBuiltinBlock, 'validate_deployment_selection', 'cyclic install-time co-requisite preflight'],
  [registryValidationBlock, 'co_requisite', 'co-requisite leaked into registry dependency comparison'],
  [manifestCorequisites, 'validate_effective_policy_corequisites', 'duplicate host effective-policy guard'],
  [manifestCorequisites, 'validate_corequisite_toggle', 'duplicate host lifecycle guard'],
  [tenantLifecycle, 'validate_corequisite_toggle', 'server lifecycle duplicate guard'],
  [effectivePolicy, 'validate_effective_policy_corequisites', 'server effective-policy duplicate guard'],
  [compensationBlock, 'plan.previous_effective_enabled,', 'effective availability reused as compensation target'],
  [catalog, 'rustok_commerce_foundation::entities', 'foreign foundation entity import'],
  [commands, 'inventory_item::Entity', 'direct Inventory entity access'],
  [commands, 'inventory_level::Entity', 'direct Inventory level access'],
  [commands, 'stock_location::Entity', 'direct stock location access'],
  [commands, 'reservation_item::Entity', 'direct reservation access'],
  [commands, 'price::Entity', 'direct Pricing entity access'],
  [commands, 'FROM inventory_', 'direct Inventory SQL'],
  [commands, 'INTO inventory_', 'direct Inventory SQL write'],
  [commands, 'FROM prices', 'direct Pricing SQL'],
  [commands, 'INTO prices', 'direct Pricing SQL write'],
  [pricingPort, 'use sea_orm::', 'portable Pricing lifecycle storage coupling'],
  [pricingPort, 'rustok_core::', 'portable Pricing lifecycle core coupling'],
  [pricingAdapter, 'rustok_product::', 'Pricing reverse-lifecycle owner runtime coupling'],
  [pricingIndex, 'rustok_product::', 'Pricing baseline must not import Product runtime'],
  [pricingCommands, 'rustok_product::', 'direct Pricing commands must not import Product runtime'],
  [pricingScope, 'rustok_product::', 'Pricing SKU scope must not lock Product runtime directly'],

]) forbidText(source, value, label);

if (evidence.status !== 'product_lifecycle_staged_recovery_source_complete_unvalidated') {
  failures.push(`evidence status mismatch: ${evidence.status}`);
}
const coRequisites = [...(evidence.module_topology?.product_co_requisites ?? [])].sort();
if (JSON.stringify(coRequisites) !== JSON.stringify(['inventory', 'pricing'])) {
  failures.push(`evidence Product co-requisites mismatch: ${JSON.stringify(coRequisites)}`);
}
for (const [key, expected] of [
  ['ordinary_reverse_dependencies_forbidden', true],
  ['co_requisites_are_ordering_dependencies', false],
  ['static_default_selection_enforcement_source_complete', true],
  ['tenant_lifecycle_corequisite_guard_source_complete', true],
  ['effective_policy_corequisite_guard_source_complete', true],
  ['canonical_policy_revision_corequisite_identity_source_complete', true],
  ['owner_corequisite_decision_explanation_source_complete', true],
  ['lifecycle_ordering_separated_from_corequisite_availability_source_complete', true],
  ['staged_intent_recovery_semantics_source_complete', true],
  ['inherited_override_recovery_source_complete', true],
  ['legacy_recovery_without_selected_state_fails_closed', true],
  ['co_requisite_control_plane_execution_proven', false],
  ['tenant_lifecycle_corequisite_execution_proven', false],
  ['standalone_product_write_activation_proven', false],
]) {
  if (evidence.module_topology?.[key] !== expected) {
    failures.push(`evidence module_topology.${key} must be ${expected}`);
  }
}
if (evidence.product_boundary?.foreign_owner_entities_imported !== false ||
    evidence.product_boundary?.foreign_owner_tables_queried_directly !== false ||
    evidence.product_boundary?.owner_bootstrap_services_only !== true) {
  failures.push('evidence Product owner boundary mismatch');
}
for (const key of [
  'static_default_selection_enforcement_source_complete',
  'tenant_lifecycle_corequisite_guard_source_complete',
  'effective_policy_corequisite_guard_source_complete',
  'canonical_policy_revision_corequisite_identity_source_complete',
  'owner_corequisite_decision_explanation_source_complete',
  'lifecycle_ordering_separated_from_corequisite_availability_source_complete',
  'staged_intent_recovery_semantics_source_complete',
]) {
  if (evidence.decision?.[key] !== true) failures.push(`evidence decision.${key} must be true`);
}
if (evidence.decision?.containment_complete !== true ||
    evidence.decision?.corequisite_contract_declared !== true ||
    evidence.decision?.dependency_contract_resolved !== true) {
  failures.push('evidence decision must mark the Product dependency/collaboration source contract resolved');
}
for (const key of [
  'tests_run',
  'cargo_run',
  'format_run',
  'verifiers_run',
  'workflow_checks_run',
  'ci_run',
  'static_default_selection_execution_proven',
  'tenant_lifecycle_execution_proven',
  'effective_policy_guard_execution_proven',
  'policy_cache_identity_execution_proven',
  'staged_intent_recovery_execution_proven',
  'migration_execution_proven',
  'standalone_activation_proven',
  'non_default_deployment_selection_proven',
  'transaction_rollback_proven',
]) {
  if (evidence.validation?.[key] !== false) {
    failures.push(`evidence validation.${key} must remain false`);
  }
}

if (failures.length > 0) {
  console.error('Product lifecycle collaboration verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '✔ Product co-requisite policy identity, ordinary ordering separation, and exact staged tenant-intent recovery are source-locked; maintainer execution evidence remains open',
);
