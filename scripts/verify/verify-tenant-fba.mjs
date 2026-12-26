import { readFileSync } from 'node:fs';
import { requirePortSurface } from './lib/rust-public-surface.mjs';
import { containsMarker } from './lib/source-text.mjs';

const root = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const json = (path) => JSON.parse(read(path));
const fail = (message) => { console.error(`[verify-tenant-fba] ${message}`); process.exit(1); };
const sameSet = (actual, expected) => Array.isArray(actual) && Array.isArray(expected) && actual.length === expected.length && expected.every((item) => actual.includes(item));

const registryPath = 'crates/modules/rustok-tenant/contracts/tenant-fba-registry.json';
const evidencePath = 'crates/modules/rustok-tenant/contracts/evidence/tenant-contract-test-static-matrix.json';
const registry = json(registryPath);
const evidence = json(evidencePath);
const manifest = read('crates/modules/rustok-tenant/rustok-module.toml');
const plan = read('crates/modules/rustok-tenant/docs/implementation-plan.md');
const central = read('docs/modules/registry.md');
const cargo = read('crates/modules/rustok-tenant/Cargo.toml');
const lib = read('crates/modules/rustok-tenant/src/lib.rs');
const dto = read('crates/modules/rustok-tenant/src/dto/mod.rs');
const portable = read('crates/modules/rustok-tenant/ports/src/lib.rs');
const ports = portable + '\n' + read('crates/modules/rustok-tenant/src/ports.rs');
const tenantService = read('crates/modules/rustok-tenant/src/services/tenant_service.rs');
const integrationTests = read('crates/modules/rustok-tenant/tests/integration.rs');
const localeConcurrencyPostgres = read('crates/modules/rustok-tenant/tests/locale_policy_concurrency_postgres.rs');
const ensureConcurrencyPostgres = read('crates/modules/rustok-tenant/tests/tenant_ensure_concurrency_postgres.rs');
const localePolicyMigration = read('crates/modules/rustok-tenant/src/migrations/m20260726_000001_enforce_tenant_locale_policy.rs');
const serverTenantMiddleware = read('apps/server/src/middleware/tenant.rs');
const serverInstallerCli = read('apps/server/src/installer_execution.rs');
const installerPersistence = read('crates/utils/rustok-installer-persistence/src/seaorm_ports.rs');
const installerController = read('apps/server/src/controllers/installer.rs');
const installerCli = read('crates/utils/rustok-installer-cli/src/lib.rs');
const authCli = read('crates/modules/rustok-auth/cli/src/lib.rs');
const tenantAdminCargo = read('crates/modules/rustok-tenant/admin/Cargo.toml');
const tenantAdminNative = read('crates/modules/rustok-tenant/admin/src/transport/native_server_adapter.rs');
const storefrontEnabledModules = read('apps/storefront/src/shared/context/enabled_modules.rs');
const storefrontEnabledModulesNative = read('apps/storefront/src/shared/context/enabled_modules_native_server_adapter.rs');

if (registry.schema_version !== 1) fail('registry schema_version must be 1');
if (registry.module !== 'tenant' || registry.role !== 'provider' || !['boundary_ready', 'transport_verified'].includes(registry.status)) fail('registry identity/status drift');
if (registry.contract_id !== 'tenant.read_projection' || Object.hasOwn(registry, 'contract_version')) fail('unversioned contract identity drift');
const [port] = registry.ports ?? [];
if (!port || port.name !== 'TenantReadPort') fail('TenantReadPort missing');
if (Object.hasOwn(port, 'contract_version') || Object.hasOwn(port, 'contract_id')) fail('declare the contract identity only at the registry root');
if (!port.operations.includes('read_tenant')) fail('port lacks read_tenant');
if (port.context !== 'crates/modules/rustok-tenant/ports/src/lib.rs::PortContext' || port.error !== 'crates/modules/rustok-tenant/ports/src/lib.rs::PortError') fail('context/error drift');
if (port.deadline_required !== true || port.idempotency_required !== false) fail('tenant read projection must be read-like with deadline semantics');
if (!manifest.includes('[fba.provider]') || !manifest.includes('registry = "contracts/tenant-fba-registry.json"') || !manifest.includes('contract_id = "tenant.read_projection"') || /^[ 	]*contract_version\s*=/m.test(manifest)) fail('manifest metadata drift');
if (!cargo.includes('rustok-api.workspace = true')) fail('tenant FBA provider must depend on shared rustok-api PortContext/PortError');
{
  // The registry names the ports consumers import; the crate root has to publish exactly those,
  // whichever re-export shape it uses (the wildcard is accepted, explicit lists are preferred).
  const surface = requirePortSurface(lib, registry);
  if (!surface.ok) fail(surface.message);
}
for (const marker of ['trait TenantReadPort', 'impl TenantReadPort for crate::TenantService', 'context.require_policy(PortCallPolicy::read())?', 'TenantReadRequest', 'TenantReadProjection', 'TenantReadSelector::Domain', 'get_tenant_by_domain', 'tenant.slug_empty', 'tenant.domain_empty', 'PortErrorKind::Validation', 'PortContext', 'PortError']) {
  if (!ports.includes(marker)) fail(`ports source missing ${marker}`);
}
if (ports.includes('require_write_semantics()?')) fail('tenant read port must not require write idempotency');
if (!ports.includes('Serialize, Deserialize')) fail('tenant FBA DTOs must be serializable');
if (!ports.includes('.replace_locale_policy_owned(tenant_id, request, &idempotency_key)')) {
  fail('tenant locale writes must delegate to the owner transaction');
}
const tenantList = (tenantService.split('pub async fn list_tenants(')[1] ?? '')
  .split('pub async fn list_active_tenant_ids_after(')[0];
const tenantListSnapshot = (tenantService.split('async fn begin_tenant_list_snapshot(')[1] ?? '')
  .split('fn tenant_module_projection_query(')[0];
for (const marker of [
  'let snapshot = begin_tenant_list_snapshot(&self.db).await?;',
  'tenant_list_page_on(&snapshot, page, per_page).await?',
  'snapshot.commit().await?',
  'Some(IsolationLevel::RepeatableRead)',
  'Some(AccessMode::ReadOnly)',
  '.paginate(snapshot, per_page)',
  'paginator.num_items().await?',
  'paginator.fetch_page(page_index).await?',
]) {
  if (!containsMarker(tenantList + tenantListSnapshot, marker)) fail(`tenant list snapshot missing ${marker}`);
}

const localeOwnerRead = (tenantService.split('async fn read_locale_policy_owned(')[1] ?? '')
  .split('async fn replace_locale_policy_owned(')[0];
if (!containsMarker(localeOwnerRead, 'Self::read_locale_policy_on(&self.db, tenant_id).await') ||
    !containsMarker(localeOwnerRead, 'tenant::Entity::find_by_id(tenant_id).find_with_related(tenant_locale::Entity).all(db)')) {
  fail('tenant locale reads must obtain the tenant default and child rows in one statement');
}
const sqliteLocaleRead = (tenantService.split('async fn read_sqlite_locale_policy(')[1] ?? '')
  .split('fn locale_policy_projection(')[0];
for (const marker of [
  'read_sqlite_locale_policy(db, tenant_id).await',
  'WHERE id COLLATE NOCASE IN (?1, ?2, ?3) LIMIT 2',
  'LEFT JOIN matched AS parent ON facts.parent_count = 1',
  'LEFT JOIN tenant_locales AS child ON child.tenant_id = parent.id',
]) {
  if (!containsMarker(localeOwnerRead + sqliteLocaleRead, marker)) {
    fail(`SQLite locale snapshot missing ${marker}`);
  }
}
const localeOwnerWrite = tenantService.split('async fn replace_locale_policy_owned(')[1] ?? '';
const writeFence = localeOwnerWrite.indexOf('lock_tenant_for_owner_write(&txn, tenant_id)');
const receiptRead = localeOwnerWrite.indexOf('tenant_locale_policy_receipt::Entity::find()');
const revisionRead = localeOwnerWrite.indexOf('locale_policy_revision(existing.iter().map(|row| row.policy_revision))');
if (writeFence === -1 || receiptRead <= writeFence || revisionRead <= receiptRead) {
  fail('tenant locale writes must acquire the owner fence before reading the receipt and revision');
}

for (const marker of [
  'pub struct TenantService {',
  '.publish_in_tx(txn, tenant_id, None, event)',
  'transactional Events publisher is unavailable',
  'DomainEvent::TenantCreated',
  'DomainEvent::TenantUpdated',
]) {
  if (!tenantService.includes(marker)) fail(`tenant lifecycle owner source missing ${marker}`);
}
// The invariant is the replay sequence, not one spelling of it: `ensure_tenant` normalizes the slug,
// tries the owner command, and on a slug conflict re-reads the concurrent winner.
// Matching is layout-tolerant (see lib/source-text.mjs) because the call and the arguments were
// reformatted when the input gained validation.
for (const marker of [
  'validate_slug(&input.slug)',
  'match self.create_tenant(CreateTenantInput {',
  'self.get_tenant_by_slug(&slug).await',
  'Ok(existing) => reuse_provisioned_tenant(existing, domain.as_deref())',
  'Ok(existing) => return reuse_provisioned_tenant(existing, domain.as_deref()),',
  'TenantError::ProvisioningDomainMismatch(existing.slug)',
  'Err(error @ TenantError::SlugAlreadyExists(_))',
  'Err(TenantError::NotFound) => Err(error)',
]) {
  if (!containsMarker(tenantService, marker)) fail(`tenant ensure concurrency replay missing ${marker}`);
}
for (const forbidden of [
  'OutboxEventWriter',
  'OutboxTransport',
  'pub async fn toggle_module(',
  'pub async fn update_tenant_module_settings(',
  'ToggleModuleInput',
  'TenantModuleActiveModel',
  'DomainEvent::TenantModuleToggled',
]) {
  if (tenantService.includes(forbidden)) fail(`tenant owner contains forbidden compatibility path ${forbidden}`);
}
if (dto.includes('struct ToggleModuleInput')) fail('tenant DTO surface must not expose ToggleModuleInput');
if (lib.includes('ToggleModuleInput')) fail('tenant crate root must not export ToggleModuleInput');
for (const forbidden of ['module_toggle_flow_legacy', '.toggle_module(', 'tenant.module.toggled']) {
  if (integrationTests.includes(forbidden)) fail(`tenant integration evidence preserves removed lifecycle bypass ${forbidden}`);
}
if (!installerPersistence.includes('TenantService::with_event_bus(self.db.clone(), events)') || !installerPersistence.includes('.ensure_tenant(CreateTenantInput')) {
  fail('installer seed path must delegate tenant creation to TenantService');
}

for (const marker of [
  'postgres_concurrent_ensure_tenant_replays_unique_winner',
  'pg_advisory_xact_lock',
  'tenant_ensure_insert_barrier',
  'service_a.ensure_tenant(input_a)',
  'service_b.ensure_tenant(input_b)',
  'wait_for_lock_waiters(',
  "wait_event_type = 'Lock'",
  'assert_eq!(first.0.id, second.0.id);',
  'assert_ne!(first.1, second.1);',
  'assert_eq!(tenant_count, 1);',
  'assert_eq!(locale_count, 2);',
  'event.event_type == "tenant.created"',
  '.or_else(|_| std::env::var("DATABASE_URL"))',
]) {
  if (!ensureConcurrencyPostgres.includes(marker)) fail(`PostgreSQL tenant ensure race evidence missing ${marker}`);
}

for (const marker of [
  'INSERT INTO tenant_locales (',
  'WHERE tl.tenant_id = t.id',
  'ADD COLUMN default_tenant_guard BINARY(16)',
  'CASE WHEN is_default THEN tenant_id ELSE NULL END',
  'ADD UNIQUE INDEX uq_tenant_locales_one_default (default_tenant_guard)',
]) {
  if (!localePolicyMigration.includes(marker)) fail(`tenant locale-policy migration guard missing ${marker}`);
}
if (localePolicyMigration.indexOf('INSERT INTO tenant_locales (') >= localePolicyMigration.indexOf('ADD CONSTRAINT ck_tenant_locales_default_enabled')) {
  fail('tenant locale-policy backfill must precede backend constraints');
}

for (const marker of [
  'let tenant_id = required_tenant_id(options)?;',
  'fn required_tenant_id(',
  '--tenant-id is required for oauth create-app',
  'oauth_create_app_requires_explicit_tenant_id',
  'oauth_create_app_rejects_invalid_tenant_id',
]) {
  if (!authCli.includes(marker)) fail(`auth CLI explicit tenant selection guard missing ${marker}`);
}
for (const forbidden of [
  'read_default_active_tenant(',
  'TenantService::new(db.clone())',
  'PortActor::system()',
  'oauth-create-app',
]) {
  if (authCli.includes(forbidden)) fail(`OAuth credential creation must not infer a tenant through ${forbidden}`);
}

if (tenantAdminCargo.includes('"dep:rustok-modules"')) {
  fail('tenant admin must use the host-composed policy reader without a dependency on the Modules DB implementation');
}
for (const marker of [
  '.shared_get::<SharedModuleEffectivePolicyReader>()',
  '.resolve(tenant.id)',
  'decision.enabled, decision.selection_source',
  'source: source.code().to_string()',
]) {
  if (!tenantAdminNative.includes(marker)) fail(`tenant admin single-snapshot module-policy guard missing ${marker}`);
}
for (const forbidden of [
  'enabled: if is_core',
  '.list_tenant_modules(',
  'ModuleControlPlane::new(',
  '.active_snapshot()',
  'manifest_defaults',
  'RuntimeModulesManifest',
]) {
  if (tenantAdminNative.includes(forbidden)) fail(`tenant admin must not re-read policy input through ${forbidden}`);
}

// The storefront reads the *effective* module policy through the shared owner reader. It used to read
// raw `tenant_modules` rows, which under-reported default-enabled modules and could not express the
// tri-state `enabled` column; the direct read is now the defect, not the requirement.
for (const marker of [
  'pub(crate) async fn list_enabled_modules()',
  'leptos_axum::extract::<rustok_api::TenantContext>()',
  'SharedModuleEffectivePolicyReader',
  '.resolve(tenant.id)',
]) {
  if (!containsMarker(storefrontEnabledModulesNative, marker)) fail(`storefront native module-state tenant guard missing ${marker}`);
}
for (const forbidden of [
  'tenant_slug: String',
  'get_tenant_by_slug(',
  'list_enabled_modules(tenant_slug)',
  '.list_tenant_modules(',
]) {
  if (containsMarker(storefrontEnabledModulesNative, forbidden)) fail(`storefront native module-state read trusts caller tenant through ${forbidden}`);
}
for (const marker of [
  'UiTransportPath::NativeServer => fetch_enabled_modules_server().await',
  'UiTransportPath::Graphql =>',
  'let Some(tenant_slug) = configured_tenant_slug()',
  'fetch_enabled_modules_graphql(tenant_slug).await',
  'pub async fn fetch_enabled_modules_server()',
  'list_enabled_modules()',
]) {
  if (!storefrontEnabledModules.includes(marker)) fail(`storefront enabled-modules transport split missing ${marker}`);
}
if (storefrontEnabledModules.includes('fetch_enabled_modules_server(tenant_slug')) fail('native enabled-modules transport must not receive configured tenant slug');

if (!plan.includes(`- FBA status: \`${registry.status}\``) || !plan.includes(registryPath) || !plan.includes('TenantReadPort') || !plan.includes('tenant-contract-test-static-matrix.json')) fail('local plan FBA evidence drift');
if (!central.includes('| `tenant` |') || !central.includes(registryPath) || !central.includes(`| \`tenant\` | admin | \`in_progress\` | \`${registry.status}\``)) fail('central readiness board drift');
if (registry.status === 'transport_verified' && evidence.status !== 'runtime_verified') fail('transport_verified tenant requires runtime_verified evidence');
if (evidence.schema_version !== 1 || evidence.module !== 'tenant' || evidence.status !== 'runtime_verified') fail('evidence identity drift');
if (evidence.generated_from !== registryPath || evidence.runner !== 'scripts/verify/verify-tenant-fba.mjs' || evidence.contract_id !== registry.contract_id || Object.hasOwn(evidence, 'contract_version')) fail('evidence source/runner/contract identity drift');
if (!sameSet(evidence.profiles, registry.contract_tests.profiles)) fail('evidence profile drift');
const registryCase = registry.contract_tests.cases.find((entry) => entry.operation === 'read_tenant');
const evidenceCase = evidence.cases.find((entry) => entry.operation === 'read_tenant');
if (!registryCase || !evidenceCase || evidenceCase.execution_status !== 'runtime_verified' || !sameSet(evidenceCase.assertions, registryCase.assertions)) fail('read_tenant evidence case drift');
if (evidence.fallback_smoke.status !== 'runtime_verified') fail('fallback smoke status drift');
if (!sameSet(evidence.fallback_smoke.profiles, registry.contract_tests.fallback_smoke.profiles)) fail('fallback profile drift');
if (evidence.host_integration?.status !== 'runtime_verified' || evidence.host_integration?.source !== 'apps/server/src/middleware/tenant.rs') fail('host integration evidence drift');
if (!registry.consumers?.some((entry) => entry.module === 'server-installer' && entry.profile === 'installer_provisioning_read_projection_by_slug')) fail('installer provisioning consumer metadata missing');
if (evidence.installer_integration?.status !== 'runtime_verified' || evidence.installer_integration?.source !== 'apps/server/src/installer_execution.rs') fail('installer integration evidence drift');
for (const marker of ['TenantReadPort', 'TenantService::new(ctx.db_clone())', 'tenant_read_request(identifier)', 'tenant_read_context(identifier)', '.read_tenant(tenant_port_context, tenant_request)', 'TenantReadSelector::Id', 'TenantReadSelector::Slug', 'TenantReadSelector::Domain', 'include_inactive: true', 'tenant_context_from_projection', 'CachedTenantMiss::Disabled', 'CachedTenantMiss::NotFound', 'set_negative(negative_key.clone(), reason)', 'get_or_load_with_coalescing']) {
  if (!serverTenantMiddleware.includes(marker)) fail(`server tenant middleware missing ${marker}`);
}
const installerApply = (installerController.split('async fn apply(')[1] ?? '')
  .split('\nasync fn ')[0];
const authenticateApply = installerApply.indexOf('require_setup_token(&headers)?');
const admitRollout = installerApply.indexOf('require_installer_deployment(deployment_available)?');
const firstPreparation = installerApply.indexOf('InstallerPersistenceService::new');
const bindTarget = installerApply.indexOf('bind_host_install_plan(');
if (authenticateApply === -1 || admitRollout <= authenticateApply ||
    firstPreparation <= admitRollout || bindTarget <= admitRollout) {
  fail('installer apply must reject absent deployment capability before target binding or job persistence');
}
const cliApply = (installerCli.split('async fn install_apply_command(')[1] ?? '')
  .split('async fn install_status_command(')[0];
const cliCapability = cliApply.indexOf('if !dry_run && !deployment_available');
const cliPlan = cliApply.indexOf('parse_install_plan(args, Some(dry_run))?');
if (cliCapability === -1 || cliPlan <= cliCapability ||
    !cliApply.includes('DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE')) {
  fail('CLI apply must explain absent deployment capability before parsing the target plan');
}

if (!containsMarker(serverInstallerCli, 'verify_installer_identity(runtime, plan, tenant_id).await?')) {
  fail('HTTP installer must delegate tenant and administrator checks to shared verification');
}
for (const marker of [
  'verify_installer_identity(db, plan, tenant_id).await?',
  /TenantService::read_tenant_on\(\s*&snapshot,\s*PortContext::new\(/,
  'Some(IsolationLevel::RepeatableRead)',
  'Some(AccessMode::ReadOnly)',
  'TenantReadSelector::Slug(plan.tenant.slug.clone())',
  'include_inactive: true',
  'if !tenant.is_active',
  'verify_installer_admin_on(&snapshot, tenant.id, &plan.admin.email).await?',
]) {
  if (!containsMarker(installerPersistence, marker)) fail(`shared installer snapshot missing ${marker}`);
}
for (const marker of ['tenant_read_port_requires_deadline_and_valid_slug', 'tenant_read_port_preserves_projection_and_inactive_degraded_mode', 'tenant_read_port_resolves_canonical_domain_and_rejects_malformed_selectors', 'tenant_locale_policy_port_replaces_with_cas_and_replays_idempotently', 'tenant_mutations_always_publish_outbox_events', 'PortErrorKind::Timeout', 'PortErrorKind::Validation', 'PortErrorKind::NotFound', 'include_inactive: true', 'TenantReadSelector::Domain', 'tenant.domain_empty']) {
  if (!integrationTests.includes(marker)) fail(`integration tests missing ${marker}`);
}
for (const marker of ['TenantService::with_event_bus', 'tenant_locale_changes_and_receipt_roll_back_with_selected_publisher_without_outbox']) {
  if (!integrationTests.includes(marker)) fail(`tenant Events integration evidence missing ${marker}`);
}
for (const marker of [
  'RUSTOK_TENANT_TEST_DATABASE_URL',
  'postgres_concurrent_locale_policy_requests_replay_one_durable_receipt',
  'wait_for_lock_waiters(',
  'FROM pg_stat_activity',
  "wait_event_type = 'Lock'",
  '.replace_locale_policy(context_a, request_a)',
  '.replace_locale_policy(context_b, request_b)',
  'blocker_transaction.commit().await?',
  'assert_eq!(first, second);',
  'assert_eq!(receipt_count, 1);',
  'assert_eq!(events.len(), 3);',
  'tenant.locale_policy_idempotency_conflict',
  '.or_else(|_| std::env::var("DATABASE_URL"))',
]) {
  if (!localeConcurrencyPostgres.includes(marker)) fail(`PostgreSQL tenant locale-policy race evidence missing ${marker}`);
}

// Translation reuses the host-selected locale policy, never a detached Tenant owner.
for (const [manifestPath, transportPath] of [
  ['crates/modules/rustok-translation/Cargo.toml', 'crates/modules/rustok-translation/src/graphql_runtime.rs'],
  ['crates/modules/rustok-translation/admin/Cargo.toml', 'crates/modules/rustok-translation/admin/src/transport/native_server_adapter.rs'],
]) {
  const consumerCargo = read(manifestPath);
  const transport = read(transportPath);
  if (!/^rustok-api\s*[.=]/m.test(consumerCargo) || /^rustok-tenant(?:-ports)?\s*[.=]/m.test(consumerCargo)) {
    fail(`${manifestPath}: Translation must use the platform language contract`);
  }
  if (!transport.includes('shared_get::<Arc<dyn LocalePolicyPort>>()') ||
      !/\.ok_or_else\([^;]*Locale policy provider is unavailable[^;]*\)\?;/.test(transport) ||
      /\bTenantService\b|\brustok_tenant(?:_ports)?::/.test(transport)) {
    fail(`${transportPath}: missing selected language binding must fail without native fallback`);
  }
}
const translationHost = read('apps/server/src/services/module_event_dispatcher.rs');
if (!translationHost.includes('rustok_tenant::application_locale_policy_port(selected_locales)') ||
    !translationHost.includes('runtime_ctx.shared_insert(locale_policies.clone())') ||
    !ports.includes('policy.tenant_id != expected')) {
  fail('host must bind language settings with project verification before application dispatch');
}

console.log('[verify-tenant-fba] Tenant FBA metadata, concurrent ensure replay, removed lifecycle bypass, effective tenant-admin module policy, trusted storefront tenant scope, explicit OAuth tenant selection, cross-backend locale migration guards, PostgreSQL locale-policy race evidence, mandatory transactional lifecycle publication, selected Translation locale contract and static evidence are consistent');
