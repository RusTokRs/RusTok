/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { compileFunction } from 'node:vm';

// Load api/email.ts by injecting mock graphqlRequest
const apiSource = readFileSync(
  new URL('./api/email.ts', import.meta.url),
  'utf8'
);
const cleanApiSource = stripTypeScriptTypes(
  apiSource
    .replace("import { graphqlRequest } from '@/lib/graphql';", '')
    .replaceAll('export ', '')
);

const createApiModule = (mockGraphqlRequest) => {
  const exports = {};
  compileFunction(
    `${cleanApiSource}\nObject.assign(exports, {
      DEFAULT_EMAIL_SETTINGS,
      PLATFORM_SETTINGS_QUERY,
      UPDATE_PLATFORM_SETTINGS_MUTATION,
      getEmailSettings,
      updateEmailSettings
    });`,
    ['graphqlRequest', 'exports']
  )(mockGraphqlRequest, exports);
  return exports;
};

// Load nav.ts by stripping type import
const navSource = readFileSync(new URL('./nav.ts', import.meta.url), 'utf8');
const cleanNavSource = stripTypeScriptTypes(
  navSource
    .replace("import type { NavItem } from '@/types';", '')
    .replaceAll('export ', '')
);
const navModule = {};
compileFunction(`${cleanNavSource}\nnavModule.emailNavItems = emailNavItems;`, [
  'navModule'
])(navModule);
const { emailNavItems } = navModule;

test('emailNavItems specifies admin access, shortcut, and correct dashboard route', () => {
  assert.equal(emailNavItems.length, 1);
  const root = emailNavItems[0];
  assert.equal(root.title, 'Platform Settings');
  assert.equal(root.url, '#');
  assert.equal(root.icon, 'settings');
  assert.deepEqual(root.access, { role: 'admin' });
  assert.equal(root.items.length, 1);
  assert.equal(root.items[0].title, 'Email');
  assert.equal(root.items[0].url, '/dashboard/email');
  assert.deepEqual(root.items[0].shortcut, ['e', 'm']);
});

test('DEFAULT_EMAIL_SETTINGS defines expected fallbacks', () => {
  const api = createApiModule(async () => ({}));
  assert.equal(api.DEFAULT_EMAIL_SETTINGS.enabled, false);
  assert.equal(api.DEFAULT_EMAIL_SETTINGS.provider, 'smtp');
  assert.equal(api.DEFAULT_EMAIL_SETTINGS.from, 'noreply@example.com');
  assert.equal(api.DEFAULT_EMAIL_SETTINGS.resetBaseUrl, 'https://example.com');
  assert.equal(api.DEFAULT_EMAIL_SETTINGS.smtpHost, '');
  assert.equal(api.DEFAULT_EMAIL_SETTINGS.smtpPort, 587);
  assert.equal(api.DEFAULT_EMAIL_SETTINGS.smtpUsername, '');
});

test('GraphQL queries and mutations expose required schema fields', () => {
  const api = createApiModule(async () => ({}));

  // Query fields
  assert.match(
    api.PLATFORM_SETTINGS_QUERY,
    /platformSettings\(category: \$category\)/
  );
  assert.match(api.PLATFORM_SETTINGS_QUERY, /category/);
  assert.match(api.PLATFORM_SETTINGS_QUERY, /settings/);
  assert.match(api.PLATFORM_SETTINGS_QUERY, /schemaVersion/);

  // Mutation fields
  assert.match(
    api.UPDATE_PLATFORM_SETTINGS_MUTATION,
    /updatePlatformSettings\(input: \$input\)/
  );
  assert.match(api.UPDATE_PLATFORM_SETTINGS_MUTATION, /success/);
  assert.match(api.UPDATE_PLATFORM_SETTINGS_MUTATION, /category/);
  assert.match(api.UPDATE_PLATFORM_SETTINGS_MUTATION, /settings/);
  assert.match(api.UPDATE_PLATFORM_SETTINGS_MUTATION, /schemaVersion/);
});

test('getEmailSettings parses valid JSON, merges with defaults, and propagates auth headers', async () => {
  const api = createApiModule(async (query, vars, bearer, tenant, options) => {
    assert.match(query, /platformSettings/);
    assert.deepEqual(vars, { category: 'email' });
    assert.equal(bearer, undefined);
    assert.equal(options.expectedSessionId, '11111111-1111-4111-8111-111111111111');
    assert.equal(tenant, 'tenant-slug');
    return {
      platformSettings: {
        category: 'email',
        settings: JSON.stringify({
          enabled: true,
          smtp: { host: 'mail.provider.org', port: 465, username: 'sender@provider.org', password: 'must-not-leak' }
        }),
        schemaVersion: 7
      }
    };
  });

  const res = await api.getEmailSettings({
    expectedSessionId: '11111111-1111-4111-8111-111111111111',
    tenantSlug: 'tenant-slug'
  });

  assert.equal(res.schemaVersion, 7);
  assert.equal(res.settings.enabled, true);
  assert.equal(res.settings.smtpHost, 'mail.provider.org');
  assert.equal(res.settings.smtpPort, 465);
  assert.equal(res.settings.smtpUsername, 'sender@provider.org');
  assert.equal(Object.hasOwn(res.settings, 'smtpPassword'), false);
  assert.equal(Object.hasOwn(res.settings, 'smtp'), false);
  assert.equal(res.settings.from, 'noreply@example.com'); // Preserved from defaults
  assert.equal(res.settings.resetBaseUrl, 'https://example.com'); // Preserved from defaults
});

test('getEmailSettings rejects unparseable JSON', async () => {
  const api = createApiModule(async () => ({
    platformSettings: {
      category: 'email',
      settings: 'unparseable-data[',
      schemaVersion: 4
    }
  }));

  await assert.rejects(api.getEmailSettings(), SyntaxError);
});

test('updateEmailSettings serializes payload and returns merged settings', async () => {
  let calledQuery = null;
  let calledVars = null;
  let calledSession = null;
  let calledTenant = null;

  const mockGraphqlRequest = async (query, vars, bearer, tenant, options) => {
    calledQuery = query;
    calledVars = vars;
    assert.equal(bearer, undefined);
    calledSession = options.expectedSessionId;
    calledTenant = tenant;
    return {
      updatePlatformSettings: {
        success: true,
        category: 'email',
        settings: JSON.stringify({
          enabled: true,
          from: 'admin@rustok.io',
          smtpHost: 'smtp.rustok.io',
          smtpPort: 587
        }),
        schemaVersion: 9
      }
    };
  };

  const api = createApiModule(mockGraphqlRequest);
  const updated = await api.updateEmailSettings(
    { ...api.DEFAULT_EMAIL_SETTINGS, enabled: true, from: 'admin@rustok.io', smtpHost: 'smtp.rustok.io' },
    8,
    { expectedSessionId: '11111111-1111-4111-8111-111111111111', tenantSlug: 'tenant-prod' }
  );

  assert.equal(updated.schemaVersion, 9);
  assert.equal(updated.settings.enabled, true);
  assert.equal(updated.settings.from, 'admin@rustok.io');
  assert.equal(updated.settings.smtpHost, 'smtp.rustok.io');
  assert.equal(updated.settings.smtpPort, 587);

  assert.match(calledQuery, /updatePlatformSettings/);
  assert.equal(calledVars.input.category, 'email');
  assert.equal(calledVars.input.expectedSchemaVersion, 8);
  assert.deepEqual(JSON.parse(calledVars.input.settings), {
    enabled: true,
    provider: 'smtp',
    from: 'admin@rustok.io',
    reset_base_url: api.DEFAULT_EMAIL_SETTINGS.resetBaseUrl,
    smtp: { host: 'smtp.rustok.io', port: 587, username: '' }
  });
  assert.equal(calledSession, '11111111-1111-4111-8111-111111111111');
  assert.equal(calledTenant, 'tenant-prod');
});

test('updateEmailSettings rejects an unparseable response', async () => {
  const api = createApiModule(async () => ({
    updatePlatformSettings: {
      success: true,
      category: 'email',
      settings: 'corrupt-json',
      schemaVersion: 6
    }
  }));

  await assert.rejects(api.updateEmailSettings(api.DEFAULT_EMAIL_SETTINGS, 5), SyntaxError);
});

test('updateEmailSettings propagates a stale-revision conflict without replacing the snapshot', async () => {
  const conflict = new Error(
    'CONFLICT: Settings were changed concurrently; re-read the category and retry'
  );
  const api = createApiModule(async (_query, variables) => {
    assert.equal(variables.input.expectedSchemaVersion, 7);
    throw conflict;
  });

  await assert.rejects(
    api.updateEmailSettings(api.DEFAULT_EMAIL_SETTINGS, 7),
    (error) => error === conflict
  );
});

test('email settings reads reject a missing revision instead of inventing a CAS baseline', async () => {
  const api = createApiModule(async () => ({
    platformSettings: { category: 'email', settings: '{}' }
  }));

  await assert.rejects(api.getEmailSettings(), TypeError);
});

test('updateEmailSettings rejects an unsuccessful mutation instead of showing a saved toast', async () => {
  const api = createApiModule(async () => ({
    updatePlatformSettings: {
      success: false, category: 'email', settings: '{}', schemaVersion: 7
    }
  }));
  await assert.rejects(api.updateEmailSettings(api.DEFAULT_EMAIL_SETTINGS, 6), /not saved/);
});

test('email settings reject invalid known field types and SMTP ports', async () => {
  for (const settings of [{ enabled: 'false' }, { smtp: null }, { smtp: { port: 0 } }]) {
    const api = createApiModule(async () => ({
      platformSettings: { category: 'email', settings: JSON.stringify(settings), schemaVersion: 1 }
    }));
    await assert.rejects(api.getEmailSettings(), TypeError);
  }
});
