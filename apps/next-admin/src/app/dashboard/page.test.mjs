import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { createRequire } from 'node:module';
import React from 'react';
import * as jsx from 'react/jsx-runtime';

const require = createRequire(import.meta.url);
const { transformSync } = require('next/dist/compiled/babel/core');

async function dashboard({
  enabledModules = [],
  error,
  profile = null,
  usersDecision
} = {}) {
  const calls = [];
  let request;
  let result = { status: 'loading' };
  const component = () => null;
  const mocks = {
    'next/link': { default: component },
    react: { default: React, useCallback: (fn) => fn },
    'next-auth/react': {
      useSession: () => ({
        data: {
          user: { name: 'Old sign-in name', email: 'admin@example.test' }
        }
      })
    },
    '@/entities/user/dashboard-profile': {
      useDashboardProfile: () => ({ observation: { profile } })
    },
    '@/shared/hooks/use-dashboard-session-scope': {
      useDashboardSessionScope: () => ({
        scope: {
          key: 'key',
          tenantSlug: 'tenant',
          tenantId: 'tenant-id',
          sessionId: 'session-id'
        }
      })
    },
    '@/shared/hooks/use-admin-query': {
      useAdminQuery: (load) => {
        request = load();
        return { result };
      }
    },
    '@/shared/lib/enabled-modules-context': {
      useEnabledModulesContext: () => ({ enabledModules })
    },
    '@/shared/api/graphql': {
      graphqlRequest: async (query, vars, bearer, tenantSlug, options) => {
        calls.push({ bearer, tenantSlug, options });
        if (error) throw error;
        return query.includes('DashboardStats')
          ? { dashboardStats: { totalUsers: 7, usersChange: 0 } }
          : { recentActivity: [] };
      }
    },
    '@/shared/ui/shadcn/badge': { Badge: component },
    '@/shared/ui/shadcn/button': { Button: component },
    '@/shared/ui/shadcn/card': {
      Card: component,
      CardContent: component,
      CardDescription: component,
      CardFooter: component,
      CardHeader: component,
      CardTitle: component
    },
    '@/widgets/app-shell': { PageContainer: component },
    '@/widgets/stats-card': { StatCard: component },
    '@/modules': { getAdminComponentsForSlot: () => [] },
    '@rustok/auth-admin': { usersDirectoryCapability: 'auth.users.directory' },
    '@/shared/lib/admin-capability-access': {
      useAdminCapabilityDecisions: () =>
        new Map(
          usersDecision
            ? [['auth.users.directory', { status: usersDecision }]]
            : []
        )
    },
    '@tabler/icons-react': {
      IconArrowUpRight: component,
      IconPackage: component,
      IconUsers: component
    },
    'react/jsx-runtime': jsx
  };
  const source = await readFile(new URL('./page.tsx', import.meta.url), 'utf8');
  const code = transformSync(source, {
    filename: 'page.tsx',
    configFile: false,
    babelrc: false,
    presets: [
      [
        require('next/babel'),
        {
          'preset-env': { modules: 'commonjs', targets: { node: 'current' } },
          'preset-react': { runtime: 'automatic' }
        }
      ]
    ]
  }).code;
  const loaded = { exports: {} };
  new Function('module', 'exports', 'require', code)(
    loaded,
    loaded.exports,
    (name) => {
      if (name.startsWith('@babel/runtime/helpers/')) return require(name);
      assert.ok(Object.hasOwn(mocks, name), `unexpected import ${name}`);
      return mocks[name];
    }
  );
  const render = async () => {
    loaded.exports.default();
    result = await request.then(
      (data) => ({ status: 'ready', data }),
      (reason) => ({ status: 'error', message: reason.message })
    );
    const page = loaded.exports.default();
    await request.catch(() => {});
    return page;
  };
  return { page: render, calls };
}

function text(element) {
  if (Array.isArray(element)) return element.map(text).join(' ');
  if (element && typeof element === 'object')
    return text(element.props?.children);
  return typeof element === 'string' || typeof element === 'number'
    ? String(element)
    : '';
}

test('dashboard shows overview failures instead of fabricated zero statistics', async () => {
  const { page, calls } = await dashboard({
    error: new Error('data unavailable')
  });
  const content = text(await page());
  assert.match(content, /Dashboard data is unavailable/);
  assert.match(content, /data unavailable/);
  assert.doesNotMatch(
    content,
    /modules currently enabled|Total users|No recent activity yet/
  );
  assert.ok(calls.length > 0);
  for (const call of calls) {
    assert.deepEqual(call, {
      bearer: undefined,
      tenantSlug: 'tenant',
      options: { tenantId: 'tenant-id', expectedSessionId: 'session-id' }
    });
  }
});

test('dashboard renders the validated enabled module count', async () => {
  const { page } = await dashboard({ enabledModules: ['forum', 'blog'] });
  const content = text(await page());
  assert.match(content, /2\s+modules currently enabled/);
  assert.match(content, /forum/);
  assert.match(content, /blog/);
});

test('dashboard greeting uses the observed profile instead of the sign-in name', async () => {
  const { page } = await dashboard({
    profile: { name: 'Current profile name', email: 'owner@example.test' }
  });
  assert.equal(
    (await page()).props.pageTitle,
    'Welcome back, Current profile name'
  );
});

test('dashboard falls back to email while the profile has not been observed', async () => {
  const { page } = await dashboard();
  assert.equal(
    (await page()).props.pageTitle,
    'Welcome back, admin@example.test'
  );
});

test('users quick action requires both the enabled module and owner capability', async () => {
  for (const [enabledModules, usersDecision, expected] of [
    [['auth'], 'allowed', true],
    [['auth'], 'denied', false],
    [['auth'], undefined, false],
    [[], 'allowed', false]
  ]) {
    const { page } = await dashboard({ enabledModules, usersDecision });
    assert.equal(text(await page()).includes('Manage users'), expected);
  }
});
