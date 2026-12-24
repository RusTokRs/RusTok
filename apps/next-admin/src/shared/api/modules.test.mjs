import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { stripTypeScriptTypes } from 'node:module';
import {
  ADMIN_SESSION_SIGN_IN_REQUIRED,
  ADMIN_SESSION_STATE_HEADER,
  RUSTOK_EXPECTED_SESSION_ID_HEADER,
  notifyAdminSessionState,
  subscribeAdminSessionState
} from './auth-session.ts';

const source = await readFile(new URL('./modules.ts', import.meta.url), 'utf8');
const js =
  stripTypeScriptTypes(source)
    .replace(
      /import \{[^}]*\} from ['"]\.\/auth-session['"];?/,
      "const { notifyAdminSessionState, RUSTOK_EXPECTED_SESSION_ID_HEADER } = require('./auth-session');"
    )
    .replace(
      /import \{[^}]*\} from ['\"]\.\/graphql['\"];?/,
      "const { graphqlRequest } = require('./graphql');"
    )
    .replace(
      /import \{[^}]*\} from ['\"]\.\/http['\"];?/,
      "const { readHttpError } = require('./http');"
    )
    .replace(/export async function /g, 'async function ')
    .replace(/export const /g, 'const ') +
  '\nmodule.exports = { listModules, listInstalledModules, listTenantModules, getTenantModuleSettings, fetchEnabledModules, fetchRegistryPublishRequestStatus, getModuleDependencyPreview, holdRegistryPublishRequest, rollbackModuleTransition, toggleModule, updateModuleSettings, yankRegistryRelease, unyankRegistryRelease };';

function client(
  graphqlResult = { rollbackModuleTransition: { operationId: 'operation' } },
  reply
) {
  const requests = [];
  const graphqlCalls = [];
  const mockModule = { exports: {} };
  const fetch = async (url, options) => {
    requests.push({ url, ...options });
    return reply
      ? reply()
      : { ok: true, json: async () => ({ accepted: true }) };
  };
  const graphqlRequest = async (...args) => {
    graphqlCalls.push(args);
    return typeof graphqlResult === 'function'
      ? graphqlResult(...args)
      : graphqlResult;
  };
  const readHttpError = async () => 'http-error';
  const require = (name) => {
    if (name === './graphql') return { graphqlRequest };
    if (name === './http') return { readHttpError };
    if (name === './auth-session')
      return { notifyAdminSessionState, RUSTOK_EXPECTED_SESSION_ID_HEADER };
    assert.fail(`unexpected require: ${name}`);
  };
  const crypto = { randomUUID: () => 'generated-key' };
  new Function(
    'module',
    'exports',
    'require',
    'fetch',
    'crypto',
    'process',
    js
  )(mockModule, mockModule.exports, require, fetch, crypto, {
    env: { NEXT_PUBLIC_API_URL: 'https://api.example.test' }
  });
  return { api: mockModule.exports, requests, graphqlCalls };
}

const navigationSnapshot = `sha256:${'a'.repeat(64)}`;
function navigationPage(
  enabledSlugs,
  totalCount = enabledSlugs.length,
  hasNextPage = false,
  snapshot = navigationSnapshot
) {
  return {
    moduleNavigation: {
      enabledSlugs,
      snapshot,
      pageInfo: { totalCount, hasNextPage }
    }
  };
}

test('availability rejects malformed, duplicate or incomplete slug batches', async () => {
  for (const reply of [
    { moduleNavigation: null },
    navigationPage([1]),
    navigationPage(['']),
    navigationPage(['forum\n']),
    navigationPage(['forum', 'forum']),
    navigationPage(['forum'], 2),
    navigationPage([], 1, true),
    navigationPage(['forum'], 1, true),
    navigationPage(['forum'], 1, false, '')
  ]) {
    await assert.rejects(client(reply).api.fetchEnabledModules(), /Invalid/);
  }
  assert.deepEqual(
    await client(navigationPage(['forum'])).api.fetchEnabledModules(),
    ['forum']
  );
  assert.deepEqual(
    await client(navigationPage([])).api.fetchEnabledModules(),
    []
  );
});

test('navigation reads more than 100 modules using only its tenant-scoped pages', async () => {
  const server = await readFile(
    new URL('../../../../server/src/graphql/queries.rs', import.meta.url),
    'utf8'
  );
  assert.match(server, /limit\.unwrap_or\(100\)\.clamp\(1, 100\)/);
  assert.match(
    server,
    /async fn module_effective_policy[\s\S]*?ensure_modules_read_permission\(ctx\)/
  );
  const modules = Array.from({ length: 121 }, (_, index) => `module_${index}`);
  const calls = [];
  const { api } = client();
  const result = await api.fetchEnabledModules({
    token: 'token',
    tenantSlug: 'tenant',
    tenantId: 'tenant-id',
    expectedSessionId: 'session-id',
    graphql: async (...args) => {
      calls.push(args);
      const offset = args[1].pagination.offset;
      return navigationPage(
        modules.slice(offset, offset + 100),
        121,
        offset === 0
      );
    }
  });
  assert.deepEqual(result, modules);
  assert.equal(calls.length, 2);
  assert.deepEqual(
    calls.map((call) => call[1]),
    [
      { pagination: { offset: 0, limit: 100 }, snapshot: null },
      { pagination: { offset: 100, limit: 100 }, snapshot: navigationSnapshot }
    ]
  );
  assert.ok(
    calls.every(
      (call) =>
        call[0].includes('moduleNavigation(') &&
        !call[0].includes('moduleEffectivePolicy') &&
        call[2] === 'token' &&
        call[3] === 'tenant' &&
        call[4].tenantId === 'tenant-id' &&
        call[4].expectedSessionId === 'session-id'
    )
  );
});

test('navigation never returns a mixed or partial result when a later page changes or fails', async () => {
  const { api } = client();
  const first = Array.from({ length: 100 }, (_, index) => `module_${index}`);
  for (const second of [
    navigationPage(['brand'], 101, false, `sha256:${'b'.repeat(64)}`),
    navigationPage(['brand'], 100, false),
    navigationPage([first[0]], 101, false),
    navigationPage([], 101, false),
    new Error('navigation changed')
  ]) {
    await assert.rejects(
      api.fetchEnabledModules({
        graphql: async (_query, { pagination }) => {
          if (pagination.offset === 0) return navigationPage(first, 101, true);
          if (second instanceof Error) throw second;
          return second;
        }
      })
    );
  }
});

test('settings write forwards its frozen request and transport scope and validates the response', async () => {
  const { api } = client();
  const calls = [];
  const response = {
    moduleSlug: 'forum',
    settings: '{"n":1}',
    enabled: true,
    revision: 9
  };
  const opts = {
    expectedSessionId: '11111111-1111-4111-8111-111111111111',
    tenantSlug: 'tenant',
    tenantId: 'tenant-id',
    locale: 'ru',
    graphqlUrl: '/api/graphql',
    graphql: async (...args) => {
      calls.push(args);
      return { updateModuleSettings: response };
    }
  };
  assert.equal(
    await api.updateModuleSettings('forum', '{"n":1}', 8, 'key', opts),
    response
  );
  assert.deepEqual(calls[0][1], {
    moduleSlug: 'forum',
    settings: '{"n":1}',
    expectedRevision: 8,
    idempotencyKey: 'key'
  });
  assert.equal(calls[0][2], undefined);
  assert.equal(calls[0][3], 'tenant');
  assert.deepEqual(calls[0][4], {
    expectedSessionId: opts.expectedSessionId,
    tenantId: 'tenant-id',
    locale: 'ru',
    graphqlUrl: '/api/graphql'
  });
  for (const invalid of [
    null,
    { ...response, moduleSlug: 'other' },
    { ...response, revision: 7 },
    { ...response, revision: NaN },
    { ...response, settings: null },
    { ...response, enabled: null }
  ]) {
    await assert.rejects(
      api.updateModuleSettings('forum', '{}', 8, 'key', {
        graphql: async () => ({ updateModuleSettings: invalid })
      }),
      /response is invalid/
    );
  }
});

test('registry status and decisions preserve the request identity and replay key', async () => {
  const { api, requests } = client();
  const opts = {
    expectedSessionId: '11111111-1111-4111-8111-111111111111',
    tenantId: 'tenant-id',
    tenantSlug: 'tenant'
  };
  const requestId = 'rpr_' + 'a'.repeat(64);
  await api.fetchRegistryPublishRequestStatus(requestId, opts);
  await api.holdRegistryPublishRequest(
    requestId,
    7,
    'reason',
    'security',
    false,
    opts,
    '22222222-2222-4222-8222-222222222222'
  );
  await api.holdRegistryPublishRequest(
    requestId,
    7,
    'reason',
    'security',
    false,
    opts,
    '22222222-2222-4222-8222-222222222222'
  );
  assert.equal(requests[0].url, '/api/rustok/registry/publish/' + requestId);
  assert.equal(
    requests[1].url,
    '/api/rustok/registry/publish/' + requestId + '/hold'
  );
  assert.equal(
    requests[1].headers['Idempotency-Key'],
    '22222222-2222-4222-8222-222222222222'
  );
  assert.equal(
    requests[2].headers['Idempotency-Key'],
    '22222222-2222-4222-8222-222222222222'
  );
  assert.equal(requests[1].headers.Authorization, undefined);
  assert.equal(
    requests[1].headers[RUSTOK_EXPECTED_SESSION_ID_HEADER],
    opts.expectedSessionId
  );
  assert.deepEqual(JSON.parse(requests[1].body), {
    schema_version: 1,
    dry_run: false,
    expectedRequestRevision: 7,
    reason: 'reason',
    reason_code: 'security'
  });
});

test('transition rollback sends the reviewed revision and the supplied replay key', async () => {
  const { api, graphqlCalls } = client();
  await api.rollbackModuleTransition('operation', 4, 'reason', 'replay-key', {
    token: 'token',
    tenantSlug: 'tenant'
  });
  assert.match(
    graphqlCalls[0][0],
    /rollbackModuleTransition\(operationId: \$operationId/
  );
  assert.deepEqual(graphqlCalls[0][1], {
    operationId: 'operation',
    expectedRevision: 4,
    reason: 'reason',
    idempotencyKey: 'replay-key'
  });
  assert.equal(graphqlCalls[0][2], 'token');
  assert.equal(graphqlCalls[0][3], 'tenant');
});

test('yank and unyank registry release post to their canonical REST endpoints with payload', async () => {
  const { api, requests } = client();
  const opts = {
    expectedSessionId: '11111111-1111-4111-8111-111111111111',
    tenantId: 'tenant-id',
    tenantSlug: 'tenant-456'
  };

  await api.yankRegistryRelease(
    'mod-a',
    7,
    '1.2.3',
    'vulnerability detected',
    'security',
    false,
    opts,
    'yank-key'
  );

  await api.unyankRegistryRelease(
    'mod-a',
    8,
    '1.2.3',
    'false alarm resolved',
    'incident_resolved',
    false,
    opts,
    'unyank-key'
  );

  assert.equal(requests[0].url, '/api/rustok/registry/yank');
  assert.equal(requests[0].method, 'POST');
  assert.equal(requests[0].headers['Idempotency-Key'], 'yank-key');
  assert.equal(requests[0].headers.Authorization, undefined);
  assert.deepEqual(JSON.parse(requests[0].body), {
    schema_version: 1,
    dry_run: false,
    expectedRevision: 7,
    slug: 'mod-a',
    version: '1.2.3',
    reason: 'vulnerability detected',
    reason_code: 'security'
  });

  assert.equal(requests[1].url, '/api/rustok/registry/unyank');
  assert.equal(requests[1].method, 'POST');
  assert.equal(requests[1].headers['Idempotency-Key'], 'unyank-key');
  assert.equal(requests[1].headers.Authorization, undefined);
  assert.deepEqual(JSON.parse(requests[1].body), {
    schema_version: 1,
    dry_run: false,
    expectedRevision: 8,
    slug: 'mod-a',
    version: '1.2.3',
    reason: 'false alarm resolved',
    reason_code: 'incident_resolved'
  });
});

test('registry signals the dispatched session on a marked 401 without replaying the write', async () => {
  const first = '11111111-1111-4111-8111-111111111111';
  const next = '22222222-2222-4222-8222-222222222222';
  const opts = {
    expectedSessionId: first,
    tenantId: 'tenant-id',
    tenantSlug: 'tenant'
  };
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  globalThis.window = {};
  let notices = 0;
  const unsubscribe = subscribeAdminSessionState(first, () => {
    notices++;
  });
  const unsubscribeNext = subscribeAdminSessionState(next, () =>
    assert.fail('wrong lineage')
  );
  const requestId = 'rpr_' + 'a'.repeat(64);
  try {
    const { api, requests } = client(undefined, () => {
      opts.expectedSessionId = next;
      return Response.json(
        { code: 'UNAUTHORIZED' },
        {
          status: 401,
          headers: {
            [ADMIN_SESSION_STATE_HEADER]: ADMIN_SESSION_SIGN_IN_REQUIRED
          }
        }
      );
    });
    await assert.rejects(
      api.holdRegistryPublishRequest(
        requestId,
        7,
        undefined,
        undefined,
        false,
        opts,
        first
      )
    );
    assert.equal(notices, 1);
    assert.equal(requests.length, 1);
    assert.equal(requests[0].headers[RUSTOK_EXPECTED_SESSION_ID_HEADER], first);
    assert.equal(requests[0].headers['Idempotency-Key'], first);
  } finally {
    unsubscribe();
    unsubscribeNext();
    if (originalWindow)
      Object.defineProperty(globalThis, 'window', originalWindow);
    else delete globalThis.window;
  }
});

test('native install preview requests only explicit module dependencies', async () => {
  const plan = {
    revision: 23,
    missingDependencies: [],
    blockingDependents: [],
    retainedDependencies: [],
    blockedReason: null
  };
  const { api, graphqlCalls } = client({ moduleDependencyPreview: plan });
  assert.deepEqual(
    await api.getModuleDependencyPreview(
      'blog',
      'INSTALL',
      { token: 'token' },
      '0.1.0'
    ),
    plan
  );
  assert.equal(graphqlCalls.length, 1);
  const [[document, variables]] = graphqlCalls;
  assert.match(document, /^\s*query ModuleDependencyPreview/);
  assert.match(document, /\bmissingDependencies\b/);
  assert.doesNotMatch(document, /\b(?:addedConnectors|removedConnectors)\b/);
  assert.deepEqual(variables, {
    slug: 'blog',
    action: 'INSTALL',
    version: '0.1.0'
  });
});

test('settings read uses the exact owner and preserves first-save revision zero', async () => {
  const tenantModuleSettings = {
    moduleSlug: 'ai',
    settings: '{}',
    enabled: true,
    revision: 0
  };
  const settingsSchema = [
    {
      key: 'order_status',
      type: 'string',
      defaultValue: 'inherit',
      options: ['inherit', 'enabled', 'disabled']
    }
  ];
  const { api, graphqlCalls } = client({
    tenantModuleSettings,
    marketplaceModule: { slug: 'ai', settingsSchema }
  });
  const result = await api.getTenantModuleSettings('ai', {
    tenantId: 'tenant',
    expectedSessionId: 'session'
  });
  assert.deepEqual(result, { ...tenantModuleSettings, settingsSchema });
  const [document, variables, , , scope] = graphqlCalls[0];
  assert.match(document, /tenantModuleSettings\(moduleSlug: \$slug\)/);
  assert.match(document, /marketplaceModule\(slug: \$slug\)/);
  assert.deepEqual(variables, { slug: 'ai' });
  assert.deepEqual(scope, { tenantId: 'tenant', expectedSessionId: 'session' });
  for (const data of [
    { tenantModuleSettings: { ...tenantModuleSettings, moduleSlug: 'blog' } },
    {
      tenantModuleSettings,
      marketplaceModule: { slug: 'blog', settingsSchema }
    }
  ]) {
    await assert.rejects(
      client(data).api.getTenantModuleSettings('ai'),
      /unavailable/
    );
  }
});

test('toggle confirms only the requested owner state and returns its real receipt', async () => {
  const receipt = {
    moduleSlug: 'forum',
    enabled: false,
    settings: '{}',
    revision: 6
  };
  const { api, graphqlCalls } = client({ toggleModule: receipt });
  const result = await api.toggleModule('forum', false, 5, 'same-command', {
    tenantId: 'tenant',
    expectedSessionId: 'session'
  });
  assert.deepEqual(result, receipt);
  assert.deepEqual(graphqlCalls[0][1], {
    moduleSlug: 'forum',
    enabled: false,
    expectedRevision: 5,
    idempotencyKey: 'same-command'
  });
  assert.deepEqual(graphqlCalls[0][4], {
    tenantId: 'tenant',
    expectedSessionId: 'session'
  });
  for (const invalid of [
    null,
    { ...receipt, moduleSlug: 'blog' },
    { ...receipt, enabled: true },
    { ...receipt, settings: null },
    { ...receipt, revision: 4 },
    { ...receipt, revision: 5.5 }
  ]) {
    await assert.rejects(
      client({ toggleModule: invalid }).api.toggleModule(
        'forum',
        false,
        5,
        'same-command'
      ),
      /does not match the request/
    );
  }
});

test('all static inventories read past page one under the original snapshot', async () => {
  const rows = Array.from({ length: 101 }, (_, index) => {
    const slug = 'module_' + index;
    return { slug, moduleSlug: slug };
  });
  const a = client((_query, { offset, limit, snapshot }) => {
    assert.equal(limit, 100);
    assert.equal(snapshot, offset === 0 ? null : navigationSnapshot);
    const page = {
      rows: rows.slice(offset, offset + limit),
      snapshot: navigationSnapshot,
      totalCount: rows.length
    };
    return {
      moduleRegistry: page,
      installedModules: page,
      tenantModules: page
    };
  });
  assert.deepEqual(await a.api.listModules(), { modules: rows });
  assert.deepEqual(await a.api.listInstalledModules(), rows);
  assert.deepEqual(await a.api.listTenantModules(), rows);
  assert.deepEqual(
    a.graphqlCalls.map(([, page]) => page.offset),
    [0, 100, 0, 100, 0, 100]
  );
});

test('static inventory never publishes rows from a changed or malformed later page', async () => {
  const rows = Array.from({ length: 100 }, (_, index) => ({
    moduleSlug: 'module_' + index
  }));
  const first = { rows, snapshot: navigationSnapshot, totalCount: 101 };
  const last = {
    rows: [{ moduleSlug: 'module_100' }],
    snapshot: navigationSnapshot,
    totalCount: 101
  };
  for (const next of [
    { ...last, snapshot: `sha256:${'b'.repeat(64)}` },
    { ...last, totalCount: 102 },
    { ...last, rows: [] },
    { ...last, rows: [rows[0]] }
  ]) {
    const { api } = client((_query, { offset }) => ({
      moduleRegistry: offset === 0 ? first : next
    }));
    await assert.rejects(api.listModules(), /Module inventory/);
  }
  const { api } = client({
    moduleRegistry: { rows: [], snapshot: navigationSnapshot, totalCount: 0 }
  });
  assert.deepEqual(await api.listModules(), { modules: [] });
});
