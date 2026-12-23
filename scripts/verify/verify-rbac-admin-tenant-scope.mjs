#!/usr/bin/env node

import { readFileSync } from 'node:fs';

const root = new URL('../../', import.meta.url);
const source = readFileSync(
  new URL('crates/modules/rustok-rbac/admin/src/transport/native_server_adapter.rs', root),
  'utf8',
);
const bootstrapEnd = source.indexOf('async fn execute_scoped_owner_request(');
const bootstrap = source.slice(0, bootstrapEnd);
const principalStart = bootstrap.indexOf('let principal = RbacControlPlanePrincipal {');
const principalEnd = bootstrap.indexOf('require_direct_control_plane_user(principal, tenant.id)', principalStart);
const principalConstruction = bootstrap.slice(principalStart, principalEnd);
const owner = readFileSync(
  new URL('crates/modules/rustok-rbac/src/control_plane.rs', root),
  'utf8',
);
const cargo = readFileSync(
  new URL('crates/modules/rustok-rbac/admin/Cargo.toml', root),
  'utf8',
);
const fail = (message) => {
  console.error(`[verify-rbac-admin-tenant-scope] ${message}`);
  process.exit(1);
};

if (bootstrapEnd < 0 || principalStart < 0 || principalEnd <= principalStart) {
  fail('Could not locate the native bootstrap and direct principal construction');
}

for (const marker of [
  'AuthPrincipalContext',
  'leptos_axum::extract::<AuthPrincipalContext>()',
  'RbacControlPlanePrincipal',
  'require_direct_control_plane_user(principal, tenant.id)',
  'tenant_id: auth.tenant_id',
  'principal_kind: principal_context.kind',
  'code = "rbac.admin_control_plane_denied"',
  'boundary = RBAC_ADMIN_BOUNDARY',
  'ServerFnError::new("RBAC admin access is denied")',
  'RBAC authentication context is temporarily unavailable',
  'RBAC principal context is temporarily unavailable',
  'RBAC tenant context is temporarily unavailable',
  'fn rbac_admin_context_error<E: std::fmt::Debug>(',
  'auth.user_id.is_nil() || auth.session_id.is_nil()',
  'leptos_axum::extract::<rustok_api::request::NativeReadScope>()',
  '.read_authenticated(async move {',
  '.shared_get::<RbacModuleAvailabilityHandle>()',
  '.permission_availability(&tenant.id)',
]) {
  if (!bootstrap.includes(marker)) fail(`RBAC Admin principal/error guard missing ${marker}`);
}

const principalIndex = bootstrap.indexOf('require_direct_control_plane_user(principal, tenant.id)');
const permissionIndex = bootstrap.indexOf('has_control_plane_read_permission(&auth.permissions)');
const policyIndex = bootstrap.indexOf('.permission_availability(&tenant.id)');
const scopeIndex = bootstrap.indexOf('.read_authenticated(async move {');
if (principalIndex < 0 || permissionIndex <= principalIndex || scopeIndex <= permissionIndex || policyIndex <= scopeIndex) {
  fail('RBAC Admin must admit the direct principal and permissions before loading tenant policy');
}

for (const forbidden of [
  'fn require_rbac_admin_tenant_scope<T>(',
  'fn rbac_admin_scope_matches<T: PartialEq>(',
  'ModuleControlPlane::new',
  'SharedModuleEffectivePolicyReader',
]) {
  if (bootstrap.includes(forbidden)) fail(`RBAC Admin retains obsolete or unsafe path ${forbidden}`);
}

// The bootstrap receipt may echo the verified session to bind subsequent
// requests. It must not use session or OAuth fields as proof of principal kind.
for (const forbidden of ['session_id:', 'client_id:', 'grant_type:']) {
  if (principalConstruction.includes(forbidden)) {
    fail(`RBAC Admin principal construction depends on ${forbidden}`);
  }
}

for (const forbidden of [
  '.map_err(ServerFnError::new)?',
  '.map_err(|error| ServerFnError::new(error))?',
]) {
  if (source.includes(forbidden)) fail(`RBAC Admin forwards internal errors via ${forbidden}`);
}

for (const marker of [
  'pub struct RbacControlPlanePrincipal',
  'pub fn has_control_plane_read_permission(',
  'Permission::SETTINGS_READ, Permission::USERS_READ',
  'pub principal_kind: AuthPrincipalKind',
  '!principal.principal_kind.is_direct_user()',
  'principal.tenant_id != tenant_id',
]) {
  if (!owner.includes(marker)) fail(`RBAC owner control-plane policy missing ${marker}`);
}

for (const forbidden of [
  'principal.client_id',
  'principal.grant_type',
  'principal.session_id',
]) {
  if (owner.includes(forbidden)) fail(`RBAC owner infers principal authority from ${forbidden}`);
}

if (!cargo.includes('tracing.workspace = true')) {
  fail('RBAC Admin structured control-plane diagnostics require direct tracing dependency');
}
if (!cargo.includes('"rustok-rbac/graphql"')) {
  fail('RBAC Admin SSR feature must activate the RBAC owner policy dependency');
}

console.log(
  '[verify-rbac-admin-tenant-scope] RBAC Admin requires a typed direct matching principal before permission admission, uses the shared tenant policy provider, and keeps context failures static publicly',
);
