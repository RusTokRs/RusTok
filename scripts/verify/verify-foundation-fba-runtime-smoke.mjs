import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const scriptPath = fileURLToPath(import.meta.url);

export class FoundationFbaRuntimeSmokeError extends Error {}

export const foundationFbaRuntimeSmokeModules = [
  {
    module: 'channel',
    contractField: 'contract_version',
    registry: 'crates/modules/rustok-channel/contracts/channel-fba-registry.json',
    smoke: 'crates/modules/rustok-channel/contracts/evidence/channel-runtime-fallback-smoke.json',
    markers: [
      ['crates/modules/rustok-channel/src/ports.rs', [
        'impl ChannelReadPort for crate::ChannelService',
        'context.require_policy(PortCallPolicy::read())?;',
        'validate_channel_read_request(&request)?;',
        'ensure_tenant_scope(tenant_id, &detail)?;',
        '!request.include_inactive && !detail.channel.is_active',
        /list_channel_details_page\(\s*tenant_id,\s*request\.page,\s*request\.per_page,\s*request\.include_inactive,?\s*\)/,
        'channel.slug_empty',
        'channel.host_target_empty'
      ]],
      ['crates/modules/rustok-channel/admin/src/transport/mod.rs', ['mod native_server_adapter;', 'mod rest_adapter;']]
    ]
  },
  {
    module: 'tenant',
    contractField: 'contract_version',
    registry: 'crates/modules/rustok-tenant/contracts/tenant-fba-registry.json',
    smoke: 'crates/modules/rustok-tenant/contracts/evidence/tenant-runtime-fallback-smoke.json',
    markers: [
      ['crates/modules/rustok-tenant/src/ports.rs', [
        'impl TenantReadPort for crate::TenantService',
        'context.require_policy(PortCallPolicy::read())?;',
        'validate_tenant_read_request(&request)?;',
        'TenantReadSelector::Id',
        'TenantReadSelector::Slug',
        'TenantReadSelector::Domain',
        'if !request.include_inactive && !tenant.is_active',
        'tenant.slug_empty',
        'tenant.domain_empty',
        'PortErrorKind::NotFound'
      ]],
      ['apps/server/src/middleware/tenant.rs', [
        'TenantReadPort',
        'tenant_read_request(identifier)',
        'tenant_read_context(identifier)',
        '.read_tenant(tenant_port_context, tenant_request)',
        'include_inactive: true',
        'CachedTenantMiss::Disabled',
        'set_negative(negative_key.clone(), reason)',
        'get_or_load_with_coalescing'
      ]],
      ['apps/server/src/installer_execution.rs', [
        'verify_installer_identity(runtime, plan, tenant_id).await?'
      ]],
      ['crates/utils/rustok-installer-persistence/src/seaorm_ports.rs', [
        'TenantService::read_tenant_on(',
        'TenantReadSelector::Slug(plan.tenant.slug.clone())',
        '.with_deadline(Duration::from_secs(15))',
        'verify_installer_admin_on(&snapshot, tenant.id, &plan.admin.email).await?'
      ]]
    ]
  },
  {
    module: 'email',
    contractField: 'contract_id',
    registry: 'crates/modules/rustok-email/contracts/email-fba-registry.json',
    smoke: 'crates/modules/rustok-email/contracts/evidence/email-runtime-fallback-smoke.json',
    markers: [
      ['crates/modules/rustok-email/ports/src/lib.rs', [
        'context\n        .require_policy(PortCallPolicy::write())',
        'email.idempotency_required',
        'email.deadline_required'
      ]],
      ['crates/modules/rustok-email/src/ports.rs', [
        'impl EmailDeliveryPort for crate::EmailService',
        'require_email_delivery_policy(&context)?;',
        'validate_delivery_request(&request)?;',
        'EmailProviderMode::DisabledNoop',
        'EmailProviderMode::Smtp',
        'PortError::invariant_violation("email.template_failed"',
        'PortError::validation("email.delivery_invalid"',
        'PortError::unavailable("email.delivery_failed"',
        'email.idempotency_required'
      ]]
    ]
  }
];

function read(root, filePath) {
  return fs.readFileSync(path.join(root, filePath), 'utf8');
}

function json(root, filePath) {
  return JSON.parse(read(root, filePath));
}

function fail(message) {
  throw new FoundationFbaRuntimeSmokeError(`[verify-foundation-fba-runtime-smoke] ${message}`);
}

function sameSet(actual, expected, label) {
  const a = [...(actual ?? [])].sort().join('|');
  const e = [...(expected ?? [])].sort().join('|');
  if (a !== e) fail(`${label} drift: expected ${e}, got ${a}`);
}

function fallbackProfiles(registry) {
  return registry.contract_tests?.fallback_smoke?.profiles ?? registry.fallback_profiles ?? [];
}

function degradedModes(registry) {
  const fallback = registry.contract_tests?.fallback_smoke?.degraded_modes;
  if (fallback) return fallback;
  return (registry.consumers ?? []).flatMap((consumer) => consumer.degraded_modes ?? []);
}

export function verifyFoundationFbaRuntimeSmoke({ root = process.cwd() } = {}) {
  for (const config of foundationFbaRuntimeSmokeModules) {
    const registry = json(root, config.registry);
    const smoke = json(root, config.smoke);

    if (registry.module !== config.module) fail(`${config.module} registry module drift`);
    if (smoke.schema_version !== 1 || smoke.module !== config.module) fail(`${config.module} smoke identity drift`);
    if (!['no_compile_executable_runtime_fallback_smoke', 'no_compile_source_locked_runtime_adapter_smoke', 'no_compile_source_locked_runtime_fallback_smoke'].includes(smoke.status)) fail(`${config.module} smoke status drift`);
    const identity = registry[config.contractField];
    if (smoke.generated_from !== config.registry || typeof identity !== 'string' || !identity || smoke[config.contractField] !== identity) {
      fail(`${config.module} smoke registry/contract identity drift`);
    }
    if (config.contractField === 'contract_id' && [registry, smoke].some((entry) => Object.hasOwn(entry, 'contract_version'))) {
      fail(`${config.module} smoke must use only the unversioned contract identity`);
    }
    if (!smoke.runner?.startsWith('scripts/verify/')) fail(`${config.module} smoke runner drift`);
    sameSet(smoke.profiles, fallbackProfiles(registry), `${config.module} fallback profiles`);
    sameSet(smoke.degraded_modes ?? degradedModes(registry), degradedModes(registry), `${config.module} degraded modes`);

    for (const profile of fallbackProfiles(registry)) {
      if (!smoke.smoke_cases?.some((entry) => entry.profile === profile)) fail(`${config.module} smoke missing profile ${profile}`);
    }
    for (const entry of smoke.smoke_cases ?? []) {
      if (!['no_compile_executable_locked', 'no_compile_source_locked'].includes(entry.execution_status)) fail(`${config.module}.${entry.operation} must be no-compile locked`);
      if (!entry.assertions?.length) fail(`${config.module}.${entry.operation} missing assertions`);
    }
    for (const [filePath, markers] of config.markers) {
      const source = read(root, filePath);
      for (const marker of markers) {
        const found = marker instanceof RegExp ? marker.test(source) : source.includes(marker);
        if (!found) fail(`${config.module} source marker missing in ${filePath}: ${marker}`);
      }
    }
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === scriptPath) {
  try {
    verifyFoundationFbaRuntimeSmoke();
    console.log('[verify-foundation-fba-runtime-smoke] foundation FBA runtime smoke metadata and source markers are consistent');
  } catch (error) {
    if (error instanceof FoundationFbaRuntimeSmokeError) {
      console.error(error.message);
      process.exit(1);
    }
    throw error;
  }
}
