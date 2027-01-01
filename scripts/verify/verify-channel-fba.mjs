import { readFileSync } from 'node:fs';
import { requirePortSurface } from './lib/rust-public-surface.mjs';

const root = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const json = (path) => JSON.parse(read(path));
const fail = (message) => { console.error(`[verify-channel-fba] ${message}`); process.exit(1); };
const sameSet = (actual, expected) => Array.isArray(actual) && Array.isArray(expected) && actual.length === expected.length && expected.every((item) => actual.includes(item));

const registryPath = 'crates/modules/rustok-channel/contracts/channel-fba-registry.json';
const evidencePath = 'crates/modules/rustok-channel/contracts/evidence/channel-contract-test-static-matrix.json';
const runtimeSmokePath = 'crates/modules/rustok-channel/contracts/evidence/channel-runtime-fallback-smoke.json';
const registry = json(registryPath);
const evidence = json(evidencePath);
const runtimeSmoke = json(runtimeSmokePath);
const manifest = read('crates/modules/rustok-channel/rustok-module.toml');
const plan = read('crates/modules/rustok-channel/docs/implementation-plan.md');
const central = read('docs/modules/registry.md');
const lib = read('crates/modules/rustok-channel/src/lib.rs');
const ports = read('crates/modules/rustok-channel/src/ports.rs');

if (registry.schema_version !== 1) fail('registry schema_version must be 1');
if (registry.module !== 'channel' || registry.role !== 'provider' || registry.status !== 'boundary_ready') fail('registry identity/status drift');
if (registry.contract_id !== 'channel.read_projection' || Object.hasOwn(registry, 'contract_version')) fail('unversioned contract identity drift');
const [port] = registry.ports ?? [];
if (!port || port.name !== 'ChannelReadPort') fail('ChannelReadPort missing');
if (Object.hasOwn(port, 'contract_version') || Object.hasOwn(port, 'contract_id')) fail('declare the contract identity only at the registry root');
for (const op of ['read_channel', 'list_channels_for_tenant']) {
  if (!port.operations.includes(op)) fail(`port lacks ${op}`);
}
if (port.context !== 'crates/modules/rustok-channel/src/ports.rs::PortContext' || port.error !== 'crates/modules/rustok-channel/src/ports.rs::PortError') fail('context/error drift');
if (port.deadline_required !== true || port.idempotency_required !== false || port.semantics !== 'read_only') fail('channel read projection must be read-only with deadline semantics');
if (!manifest.includes('[fba.provider]') || !manifest.includes('registry = "contracts/channel-fba-registry.json"') || !manifest.includes('contract_id = "channel.read_projection"') || /^[ 	]*contract_version\s*=/m.test(manifest)) fail('manifest metadata drift');
{
  // The registry names the ports consumers import; the crate root has to publish exactly those,
  // whichever re-export shape it uses (the wildcard is accepted, explicit lists are preferred).
  const surface = requirePortSurface(lib, registry);
  if (!surface.ok) fail(surface.message);
}
for (const marker of ['trait ChannelReadPort', 'impl ChannelReadPort for crate::ChannelService', 'context.require_policy(PortCallPolicy::read())?', 'ChannelReadRequest', 'ChannelListRequest', 'ChannelReadProjection', 'channel.slug_empty', 'channel.host_target_empty', 'channel.tenant_id_invalid', 'ensure_tenant_scope', 'PortErrorKind::Validation', 'PortContext', 'PortError']) {
  if (!ports.includes(marker)) fail(`ports source missing ${marker}`);
}
for (const marker of [
  'projection_deadline_budget(&context)?',
  'for detail in &items {',
  'ensure_tenant_scope(tenant_id, detail)?',
  'target.channel_id != channel_id',
  'binding.channel_id != channel_id',
  'resource != &expected',
]) {
  if (!ports.includes(marker)) fail(`Channel projection scope/deadline guard missing ${marker}`);
}
const frontendIdentity = read('crates/modules/rustok-channel/ports/src/active_selection.rs');
for (const marker of ['pub async fn admit_frontend_channel(', 'selected.id == id', 'selected.tenant_id == tenant_id', 'resolved.tenant_id != tenant_id', 'resolved.id != id', 'resolved.slug != slug']) {
  if (!frontendIdentity.includes(marker)) fail(`frontend identity proof missing ${marker}`);
}
for (const file of ['apps/server/src/graphql/queries.rs', 'apps/storefront/src/shared/context/enabled_modules_native_server_adapter.rs']) {
  const source = read(file);
  if (source.includes('ChannelStorefrontModuleAdmissionPort') || source.includes('admit_storefront_modules(') || !source.includes('admit_frontend_channel(')) {
    fail(`Module Manager/Tenant module list must not be filtered by Channel: ${file}`);
  }
}
const storefrontPolicy = read('apps/storefront/src/shared/context/enabled_modules_native_server_adapter.rs');
for (const marker of [
  'use_context::<rustok_api::HostRuntimeContext>()',
  'tenant.id.is_nil()',
  'tenant.id != request.tenant_id',
  'auth.tenant_id != tenant.id',
  'reader.0.resolve(tenant.id)',
  'effective module policy verification timed out',
]) {
  if (!storefrontPolicy.includes(marker)) fail(`Storefront policy admission is missing ${marker}`);
}
const navigationManifest = read('crates/modules/rustok-navigation/Cargo.toml');
const navigationServer = navigationManifest.match(/server\s*=\s*\[([\s\S]*?)\]/)?.[1] ?? '';
const navigationDeps = navigationManifest.split('[dependencies]')[1]?.split('[dev-dependencies]')[0] ?? '';
if (!navigationServer.includes('"dep:tokio"') || !/^tokio\s*=.*optional\s*=\s*true/m.test(navigationDeps)) {
  fail('Navigation deadlines require a normal server dependency on Tokio, not just a dev dependency');
}
const forumStorefrontManifest = read('crates/modules/rustok-forum/storefront/Cargo.toml');
const forumStorefrontSsr = forumStorefrontManifest.match(/ssr\s*=\s*\[([\s\S]*?)\]/)?.[1] ?? '';
const forumStorefrontDeps = forumStorefrontManifest.split('[dependencies]')[1]?.split('[target.')[0] ?? '';
if (!forumStorefrontSsr.includes('"dep:tokio"') || !/^tokio\s*=.*optional\s*=\s*true/m.test(forumStorefrontDeps)) {
  fail('Forum native policy deadline requires Tokio in the SSR dependency graph');
}
const navigation = read('crates/modules/rustok-navigation/src/services/channel_availability.rs');
for (const marker of [
  '.all_enabled_for(request, &["navigation"])',
  'navigation.module_policy_unavailable',
  'public_menu_refuses_unresponsive_policy_even_without_channel',
]) {
  if (!navigation.includes(marker)) fail(`Navigation policy deadline missing ${marker}`);
}
const sharedPolicy = read('crates/libs/rustok-api/src/module_policy.rs');
if (!sharedPolicy.includes('tokio::time::timeout(std::time::Duration::from_secs(2), self.0.resolve(tenant_id))') ||
    !sharedPolicy.includes('self.all_enabled(request.tenant_id, modules).await')) {
  fail('Navigation shared module-policy admission must retain its bounded read');
}
if (ports.includes('require_write_semantics()?')) fail('channel read port must not require write idempotency');
if (!ports.includes('Serialize, Deserialize')) fail('channel FBA DTOs must be serializable');
if (!plan.includes('- FBA status: `boundary_ready`') || !plan.includes(registryPath) || !plan.includes('ChannelReadPort') || !plan.includes('channel-contract-test-static-matrix.json') || !plan.includes('channel-runtime-fallback-smoke.json')) fail('local plan FBA evidence drift');
const hasChannelRow = /\|\s*`channel`\s*\|\s*admin\s*\|\s*`in_progress`\s*\|\s*`boundary_ready`/.test(central);
if (!central.includes(registryPath) || !central.includes('channel-runtime-fallback-smoke.json') || !hasChannelRow) fail('central readiness board drift');
if (evidence.schema_version !== 1 || evidence.module !== 'channel' || evidence.status !== 'static_matrix_locked') fail('evidence identity drift');
if (evidence.generated_from !== registryPath || evidence.runner !== 'scripts/verify/verify-channel-fba.mjs' || evidence.contract_id !== registry.contract_id || Object.hasOwn(evidence, 'contract_version')) fail('evidence source/runner/contract identity drift');
if (!sameSet(evidence.profiles, registry.contract_tests.profiles)) fail('evidence profile drift');
for (const op of ['read_channel', 'list_channels_for_tenant']) {
  const registryCase = registry.contract_tests.cases.find((entry) => entry.operation === op);
  const evidenceCase = evidence.cases.find((entry) => entry.operation === op);
  if (!registryCase || !evidenceCase || evidenceCase.execution_status !== 'static_locked_runtime_pending' || !sameSet(evidenceCase.assertions, registryCase.assertions)) fail(`${op} evidence case drift`);
}
if (!sameSet(evidence.fallback_smoke.profiles, registry.contract_tests.fallback_smoke.profiles)) fail('fallback profile drift');
if (runtimeSmoke.schema_version !== 1 || runtimeSmoke.module !== 'channel' || runtimeSmoke.status !== 'no_compile_executable_runtime_fallback_smoke') fail('runtime smoke identity drift');
if (runtimeSmoke.generated_from !== registryPath || runtimeSmoke.runner !== 'scripts/verify/verify-channel-runtime-fallback-smoke.mjs' || runtimeSmoke.contract_id !== registry.contract_id || Object.hasOwn(runtimeSmoke, 'contract_version')) fail('runtime smoke source/runner/contract identity drift');
if (!sameSet(runtimeSmoke.profiles, registry.contract_tests.fallback_smoke.profiles)) fail('runtime smoke profile drift');
for (const profile of registry.contract_tests.fallback_smoke.profiles) {
  if (!runtimeSmoke.smoke_cases.some((entry) => entry.profile === profile && entry.execution_status === 'no_compile_executable_locked')) fail(`runtime smoke missing executable no-compile profile ${profile}`);
}
for (const marker of ['impl ChannelReadPort for crate::ChannelService', 'context.require_policy(PortCallPolicy::read())?', 'ensure_tenant_scope', '!request.include_inactive && !detail.channel.is_active', /list_channel_details_page\(\s*tenant_id,\s*request\.page,\s*request\.per_page,\s*request\.include_inactive,?\s*\)/, 'channel.tenant_id_invalid', 'channel.slug_empty', 'channel.host_target_empty']) {
  const matches = marker instanceof RegExp ? marker.test(ports) : ports.includes(marker);
  if (!matches) fail(`runtime smoke source missing ${marker}`);
}
const transportFacade = read('crates/modules/rustok-channel/admin/src/transport/mod.rs');
const nativeAdapter = read('crates/modules/rustok-channel/admin/src/transport/native_server_adapter.rs');
const restAdapter = read('crates/modules/rustok-channel/admin/src/transport/rest_adapter.rs');
if (!transportFacade.includes('native_server_adapter') || !transportFacade.includes('rest_adapter')) fail('runtime smoke transport facade drift');
if (!nativeAdapter.includes('#[server') || !restAdapter.includes('reqwest')) fail('runtime smoke native/rest adapter markers drift');
// Selected publication language policy is additional to the historical read projection.
const localeContract = read('crates/modules/rustok-channel/ports/src/locale_policy.rs');
const localeOwner = read('crates/modules/rustok-channel/src/locale_policy.rs');
const localeMiddleware = read('apps/server/src/middleware/locale.rs');
const channelMiddleware = read('apps/server/src/middleware/channel.rs');
const schemaTypes = read('apps/server/src/graphql/types.rs');
const localeComposition = read('apps/server/src/services/module_event_dispatcher.rs');
for (const marker of ['ChannelLocalePolicyPort', 'verify_replacement', 'expected_revision', 'CHANNEL_LOCALE_POLICY_KEY', 'channel.locale_policy_missing', 'channel.locale_fallback_cycle']) {
  if (!localeContract.includes(marker)) fail('language policy contract drift: ' + marker);
}
if (localeOwner.includes('LocalePolicyPort;') || localeOwner.includes('validate_subset')) {
  fail('Channel language owner must not depend on a Tenant language reader');
}
for (const marker of ['request.policy.validate()', 'begin_write_tx', 'load_channel_for_write', 'publish_index_refresh']) {
  if (!localeOwner.includes(marker)) fail('language policy owner drift: ' + marker);
}
for (const marker of ['SharedChannelLocalePolicyPort', 'in_process_channel_locale_policy_port', 'runtime_ctx.shared_insert(locale_policies.clone())']) {
  if (!localeComposition.includes(marker)) fail('language policy selection drift: ' + marker);
}
// The embedded participant is not a remote snapshot or a Tenant language fallback.
for (const marker of ['ChannelLocalePolicyTransactionPort<T: Sync>', 'async fn read_in(', 'async fn read_for_authoring_in(', 'authoring_locale_for', 'channel.locale_authoring_disabled']) {
  if (!localeContract.includes(marker)) fail('transaction language contract drift: ' + marker);
}
for (const marker of ['lock_active_storage_namespace(transaction, tenant_id)', 'query.lock_shared()', 'query.one(transaction)', 'result.verify_scope(tenant_id, channel_id, expected_slug)', 'expected_slug.or(context.channel.as_deref())']) {
  if (!localeOwner.includes(marker) && !localeOwner.replace(/\s+/g, '').replace(/,\)/g, ')').includes(marker.replace(/\s+/g, ''))) fail('Channel transaction owner drift: ' + marker);
}
const transactionSelection = localeComposition.split('type ChannelTransactionLocales =')[1]?.split('type Locales =')[0] ?? '';
if (!transactionSelection.includes('shared_get::<Option<ChannelTransactionLocales>>()') ||
    !transactionSelection.includes('in_process_channel_locale_policy_transaction_port()') ||
    !transactionSelection.includes('extensions.insert(channel_transaction_locales)') ||
    transactionSelection.indexOf('shared_get::<Option<ChannelTransactionLocales>>()') > transactionSelection.indexOf('shared_get::<ChannelTransactionLocales>()')) {
  fail('Channel transaction selection must preserve explicit withdrawal before a bare binding');
}
if (!localeMiddleware.includes('port.read_resolved_locale_policy(context, channel)') ||
    !localeMiddleware.includes('channel_locale_snapshot') ||
    !/SelectedDeliveryChannel\(\s*context\.id\s*,?\s*\)/.test(channelMiddleware) || !localeMiddleware.includes('resolve_selected_channel_locale')) fail('host locale admission must use selected authorities');
const preparation = localeMiddleware.split('pub async fn prepare_locale(')[1]?.split('pub(crate) struct SelectedDeliveryChannel')[0] ?? '';
if (!preparation.includes('resolve_request_locale_with_preferences(&parts, None)') ||
    /read_tenant_locale_policy|get_tenant_locales_cached|read_channel_locale_projection/.test(preparation)) {
  fail('language preferences must be parsed before routing without owner-policy I/O');
}
const graphqlController = read('apps/server/src/controllers/graphql.rs');
if (!graphqlController.includes('resolve_ws_channel_locale_policy') ||
    !graphqlController.includes('locale_policy.channel_projection().cloned()') ||
    !localeMiddleware.includes('Self::Channel {') || !localeMiddleware.includes('read_channel_locale_projection(ctx, context')) {
  fail('deferred channel language must bind and revalidate its own exact selected policy');
}
const publicLanguage = schemaTypes.split('async fn site_language_selection(')[1]?.split('async fn tenant_language_selection(')[0] ?? '';
if (!publicLanguage.includes('ChannelLocaleProjection') || !publicLanguage.includes('SharedStaticModuleSettingsReader') ||
    publicLanguage.includes('TenantService::new')) fail('delivery language query must consume admitted Channel proof and the selected Modules URL settings');
if (!schemaTypes.includes('tenant_language_selection') || !schemaTypes.includes('read_channel_locale_configuration')) fail('tenant authoring and publication selectors must remain separate');
if (!nativeAdapter.includes('channel_replace_locale_policy_native') || !transportFacade.includes('channel.admin.replace_locale_policy')) fail('language editor native/REST parity missing');
const adminTable = read('crates/modules/rustok-channel/admin/src/ui/leptos/mod.rs');
if (!adminTable.includes('rustok_grid_leptos::{DataGrid, GridColumnDef}') ||
    !adminTable.includes('ChannelLanguageEditor') || !adminTable.includes('default_language') ||
    !adminTable.includes('<ChannelCard')) fail('Channel table must retain language edit and selected detail card');
// Homepage publication membership and profile CAS are owned by the same locked Channel row.
{
  const pages = read('crates/modules/rustok-pages/src/graphql/homepage_assignments.rs');
  const assign = read('crates/modules/rustok-channel/src/homepage_assignments.rs');
  const routing = read('crates/modules/rustok-channel/src/homepage_web_routing.rs');
  const commands = read('crates/modules/rustok-channel/src/homepage_commands.rs');
  const portable = read('crates/modules/rustok-channel/ports/src/homepage_write.rs');
  for (const [body, marker] of [
    [pages, 'shared_get::<Option<SharedChannelLocalePolicyPort>>()'],
    [pages, 'proof.verify_scope(tenant_id, channel_id, expected_slug)'],
    [pages, 'locale_policy_revision: observed.revision'],
    [assign, 'ChannelLocaleConfiguration::from_settings(&row.settings)'],
    [assign, 'revision != config.revision || observed != locales.as_slice()'],
    [assign, 'homepage_policy_locales(&row, expected_locale_policy, Some(&locale))?'],
    [routing, 'homepage_policy_locales(&row, expected_locale_policy, Some(&locale))?'],
    [assign, 'if request.locales != locales'],
    [routing, 'if request.locales != locales'],
    [portable, 'locale_policy_revision: i64'],
    [commands, 'Some((locale_policy_revision, &scope.locales))'],
  ]) if (!body.replace(/\s+/g, '').replace(/,\)/g, ')').includes(marker.replace(/\s+/g, ''))) fail('homepage language boundary missing ' + marker);
  if (pages.includes('Arc<dyn LocalePolicyPort>') || routing.includes('edit.site_locales')) fail('homepage may not use a competing language authority');
  if ((commands.match(/Some\(\(locale_policy_revision, &scope\.locales\)\)/g) ?? []).length !== 2) fail('both homepage commands must carry revision and exact directory into the lock');
}
console.log('[verify-channel-fba] Channel FBA provider metadata, port semantics, static evidence and source-locked runtime fallback smoke are consistent');
