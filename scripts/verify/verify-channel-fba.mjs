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
  'tokio::time::timeout(Duration::from_secs(2), reader.0.resolve(tenant_id))',
  'navigation.module_policy_timeout',
  'public_menu_refuses_unresponsive_policy_even_without_channel',
]) {
  if (!navigation.includes(marker)) fail(`Navigation policy deadline missing ${marker}`);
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
for (const marker of ['ChannelLocalePolicyPort', 'verify_replacement', 'expected_revision', 'CHANNEL_LOCALE_POLICY_KEY', 'channel.no_enabled_locales']) {
  if (!localeContract.includes(marker)) fail('language policy contract drift: ' + marker);
}
if (!/self\s*\.locale_policies\s*\.read_locale_policy\(locale_context\)/.test(localeOwner)) {
  fail('Channel must use the selected application language reader');
}
for (const marker of ['languages.validate()', 'validate_subset', 'begin_write_tx', 'load_channel_for_write', 'publish_index_refresh']) {
  if (!localeOwner.includes(marker)) fail('language policy owner drift: ' + marker);
}
for (const marker of ['SharedChannelLocalePolicyPort', 'in_process_channel_locale_policy_port', 'runtime_ctx.shared_insert(locale_policies.clone())']) {
  if (!localeComposition.includes(marker)) fail('language policy selection drift: ' + marker);
}
if (!localeMiddleware.includes('provider.read_locale_policy(context)') ||
    !localeMiddleware.includes('narrow_locale_snapshot') ||
    !channelMiddleware.includes('.narrow(&ctx, &context)')) fail('host locale admission must use selected authorities');
if (!schemaTypes.includes('tenant_language_selection') || !schemaTypes.includes('read_channel_locale_configuration')) fail('tenant authoring and publication selectors must remain separate');
if (!nativeAdapter.includes('channel_replace_locale_policy_native') || !transportFacade.includes('channel.admin.replace_locale_policy')) fail('language editor native/REST parity missing');
const adminTable = read('crates/modules/rustok-channel/admin/src/ui/leptos/mod.rs');
if (!adminTable.includes('rustok_grid_leptos::{DataGrid, GridColumnDef}') ||
    !adminTable.includes('ChannelLanguageEditor') || !adminTable.includes('default_language') ||
    !adminTable.includes('<ChannelCard')) fail('Channel table must retain language edit and selected detail card');
console.log('[verify-channel-fba] Channel FBA provider metadata, port semantics, static evidence and source-locked runtime fallback smoke are consistent');
