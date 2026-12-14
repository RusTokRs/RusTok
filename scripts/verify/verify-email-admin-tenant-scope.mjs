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
const server = source('apps/server/src/services/email_admin_settings.rs');
const failures = [];

for (const marker of [
  'leptos_axum::extract::<AuthContext>()',
  'leptos_axum::extract::<TenantContext>()',
  'auth.tenant_id != tenant.id',
  'tenant.slug != expected_tenant',
  'auth.user_id.to_string() != expected_actor',
  'has_effective_permission(&auth.permissions, &permission)',
  'Permission::SETTINGS_READ',
  '.read(auth.tenant_id)'
]) {
  if (!native.includes(marker)) failures.push(`Email native adapter is missing ${marker}`);
}

for (const marker of ['Statement::', 'HostSettingsSnapshot', 'query_one_raw', 'save_email_settings_native', 'Permission::SETTINGS_MANAGE']) {
  if (native.includes(marker)) failures.push(`Email UI adapter bypasses its owner via ${marker}`);
}

for (const marker of [
  'SettingsService::get_snapshot(&self.0, tenant_id, category::EMAIL)',
  'project_email_admin_snapshot(snapshot)'
]) {
  if (!server.includes(marker)) failures.push(`Platform Settings adapter is missing ${marker}`);
}

if (failures.length > 0) {
  console.error('Email admin scope verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(1);
}
console.log('✔ Email admin binds read-only deployment projection to the resolved tenant and Platform Settings owner');
