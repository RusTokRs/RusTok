#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const source = (file) => readFileSync(new URL(file, root), 'utf8');
const native = source('crates/modules/rustok-email/admin/src/transport/native_server_adapter.rs');
const csr = source('crates/modules/rustok-email/admin/src/transport/graphql_adapter.rs');
const next = source('apps/next-admin/packages/email/src/api/email.ts');
const query = source('apps/server/src/graphql/settings/query.rs')
  .split('async fn email_admin_settings(')[1]?.split('async fn platform_settings(')[0] ?? '';
const server = source('apps/server/src/services/email_admin_settings.rs');
const legacy = source('apps/server/src/services/settings_service.rs');
const failures = [];

for (const marker of [
  'leptos_axum::extract::<AuthContext>()',
  'leptos_axum::extract::<TenantContext>()',
  '!tenant.matches_actor(&auth)',
  'tenant.slug != expected_tenant',
  'auth.user_id.to_string() != expected_actor',
  'has_effective_permission(&auth.permissions, &rustok_api::Permission::SETTINGS_READ)',
  'Permission::SETTINGS_READ',
  'runtime.shared_get::<EmailAdminSettingsSnapshot>()'
]) {
  if (!native.includes(marker)) failures.push(`Email native adapter is missing ${marker}`);
}

for (const marker of ['Statement::', 'HostSettingsSnapshot', 'query_one_raw', 'save_email_settings_native', 'Permission::SETTINGS_MANAGE']) {
  if (native.includes(marker)) failures.push(`Email UI adapter bypasses its owner via ${marker}`);
}

for (const marker of [
  'require_tenant_settings_scope(auth, tenant.id)?',
  'has_effective_permission(&auth.permissions, &Permission::SETTINGS_READ)',
  'email_admin_settings::shared(runtime)'
]) {
  if (!query.includes(marker)) failures.push(`Email GraphQL adapter is missing ${marker}`);
}

for (const [name, client] of [['Leptos CSR', csr], ['Next Admin', next]]) {
  if (!client.includes('emailAdminSettings') || client.includes('platformSettings')) {
    failures.push(`${name} must use the typed Email deployment operation`);
  }
}

for (const marker of ['SettingsService::', 'db()', 'email.smtp.password', 'email.smtp.ca_pem']) {
  if (server.split('#[cfg(test)]')[0].includes(marker)) {
    failures.push(`Email deployment projection must not use ${marker}`);
  }
}

if (!legacy.includes('email_admin_settings::shared(ctx).settings')) {
  failures.push('Legacy Email category reads must reuse the Email deployment projection');
}

if (failures.length > 0) {
  console.error('Email admin scope verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(1);
}
console.log('✔ Email Admin uses one typed deployment read under the resolved tenant authority');
