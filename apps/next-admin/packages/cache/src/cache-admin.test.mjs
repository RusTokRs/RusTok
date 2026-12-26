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

// Load api/cache.ts by injecting mock graphqlRequest
const apiSource = readFileSync(
  new URL('./api/cache.ts', import.meta.url),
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
      CACHE_DEPLOYMENT_STATUS_QUERY,
      CACHE_HEALTH_QUERY,
      getCacheDeploymentStatus,
      getCacheHealth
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
compileFunction(`${cleanNavSource}\nnavModule.cacheNavItems = cacheNavItems;`, [
  'navModule'
])(navModule);
const { cacheNavItems } = navModule;

test('cacheNavItems specifies admin access and correct dashboard route', () => {
  assert.equal(cacheNavItems.length, 1);
  const root = cacheNavItems[0];
  assert.equal(root.title, 'System');
  assert.equal(root.url, '#');
  assert.deepEqual(root.access, { role: 'admin' });
  assert.equal(root.items.length, 1);
  assert.equal(root.items[0].title, 'Cache');
  assert.equal(root.items[0].url, '/dashboard/cache');
});

test('Cache deployment and diagnostics use distinct read-only queries', () => {
  const api = createApiModule(async () => ({}));
  assert.match(api.CACHE_HEALTH_QUERY, /cacheHealth/);
  assert.match(api.CACHE_HEALTH_QUERY, /redisConfigured/);
  assert.match(api.CACHE_HEALTH_QUERY, /redisHealthy/);
  assert.match(api.CACHE_HEALTH_QUERY, /redisError/);
  assert.match(api.CACHE_HEALTH_QUERY, /backend/);
  assert.match(api.CACHE_DEPLOYMENT_STATUS_QUERY, /cacheDeploymentStatus/);
  assert.match(api.CACHE_DEPLOYMENT_STATUS_QUERY, /backend/);
  assert.match(api.CACHE_DEPLOYMENT_STATUS_QUERY, /source/);
  assert.match(api.CACHE_DEPLOYMENT_STATUS_QUERY, /restartRequired/);
  assert.doesNotMatch(
    cleanApiSource,
    /platformSettings|updatePlatformSettings/
  );
});

test('getCacheHealth propagates session scope and tenantSlug and returns health payload', async () => {
  const mockHealth = {
    redisConfigured: true,
    redisHealthy: true,
    redisError: null,
    backend: 'redis'
  };

  const api = createApiModule(async (query, vars, bearer, tenant, options) => {
    assert.match(query, /cacheHealth/);
    assert.deepEqual(vars, {});
    assert.equal(bearer, undefined);
    assert.equal(
      options.expectedSessionId,
      '11111111-1111-4111-8111-111111111111'
    );
    assert.equal(tenant, 'tenant-alpha');
    return { cacheHealth: mockHealth };
  });

  const res = await api.getCacheHealth({
    expectedSessionId: '11111111-1111-4111-8111-111111111111',
    tenantSlug: 'tenant-alpha'
  });
  assert.deepEqual(res, mockHealth);
});

test('getCacheDeploymentStatus forwards scope and returns the actual backend', async () => {
  const status = {
    backend: 'redis',
    source: 'environment',
    restartRequired: true
  };
  const api = createApiModule(async (query, vars, bearer, tenant, options) => {
    assert.match(query, /cacheDeploymentStatus/);
    assert.deepEqual(vars, {});
    assert.equal(bearer, undefined);
    assert.equal(tenant, 'tenant-alpha');
    assert.equal(options.tenantId, '11111111-1111-4111-8111-111111111111');
    assert.equal(
      options.expectedSessionId,
      '22222222-2222-4222-8222-222222222222'
    );
    return { cacheDeploymentStatus: status };
  });
  assert.deepEqual(
    await api.getCacheDeploymentStatus({
      tenantSlug: 'tenant-alpha',
      tenantId: '11111111-1111-4111-8111-111111111111',
      expectedSessionId: '22222222-2222-4222-8222-222222222222'
    }),
    status
  );
});

test('getCacheDeploymentStatus rejects undecodable server data', async () => {
  for (const status of [
    null,
    { backend: 'unknown', source: 'default', restartRequired: true },
    { backend: 'memory', source: 'other', restartRequired: true },
    { backend: 'memory', source: 'default' }
  ]) {
    const api = createApiModule(async () => ({
      cacheDeploymentStatus: status
    }));
    await assert.rejects(api.getCacheDeploymentStatus(), TypeError);
  }
});
