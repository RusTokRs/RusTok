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
      PLATFORM_SETTINGS_QUERY,
      getEmailSettings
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

const deployment = {
  enabled: true,
  provider: 'smtp',
  from: 'sender@example.test',
  reset_base_url: 'https://example.test/reset',
  smtp: { host: 'smtp.example.test', port: 465, username: 'sender' }
};

test('email reads the active deployment document and propagates tenant/session scope', async () => {
  const api = createApiModule(async (query, vars, bearer, tenant, options) => {
    assert.match(query, /platformSettings/);
    assert.deepEqual(vars, { category: 'email' });
    assert.equal(bearer, undefined);
    assert.equal(tenant, 'tenant-slug');
    assert.equal(options.expectedSessionId, 'session');
    return {
      platformSettings: {
        category: 'email',
        settings: JSON.stringify(deployment),
        schemaVersion: 0
      }
    };
  });
  const result = await api.getEmailSettings({
    tenantSlug: 'tenant-slug',
    expectedSessionId: 'session'
  });
  assert.equal(result.settings.enabled, true);
  assert.equal(result.settings.smtpHost, 'smtp.example.test');
  assert.equal(result.settings.smtpPort, 465);
  assert.equal(result.settings.resetBaseUrl, 'https://example.test/reset');
  assert.equal(result.schemaVersion, 0);
});

test('email rejects malformed or incomplete responses instead of showing fabricated defaults', async () => {
  for (const document of [
    'broken',
    '{}',
    '[]',
    JSON.stringify({ ...deployment, enabled: 'false' })
  ]) {
    const api = createApiModule(async () => ({
      platformSettings: {
        category: 'email',
        settings: document,
        schemaVersion: 0
      }
    }));
    await assert.rejects(api.getEmailSettings());
  }
});

test('email reads reject missing revisions and wrong categories', async () => {
  for (const response of [
    { category: 'email', settings: JSON.stringify(deployment) },
    {
      category: 'cache',
      settings: JSON.stringify(deployment),
      schemaVersion: 0
    }
  ]) {
    const api = createApiModule(async () => ({ platformSettings: response }));
    await assert.rejects(api.getEmailSettings(), TypeError);
  }
});
