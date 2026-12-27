import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { compileFunction } from 'node:vm';

const source = readFileSync(
  new URL('./api/backup.ts', import.meta.url),
  'utf8'
);
const compiled = stripTypeScriptTypes(
  source
    .replace(
      "import { GraphqlError, graphqlRequest } from '@/lib/graphql';",
      ''
    )
    .replaceAll('export ', '')
);
class GraphqlError extends Error {
  constructor(code) {
    super('private driver detail');
    this.code = code;
  }
}
const connect = (request) => {
  const exports = {};
  compileFunction(
    compiled +
      '\nObject.assign(exports, { OVERVIEW_QUERY, getOverview, getScheduleSettings, changeSchedule });',
    ['graphqlRequest', 'GraphqlError', 'exports']
  )(request, GraphqlError, exports);
  return exports;
};
const scope = {
  tenantSlug: 'fixture',
  tenantId: 'tenant',
  expectedSessionId: 'session'
};

test('uses the owner operation and exact cursor; preserves decimal archive bytes', async () => {
  const cursor = 'a'.repeat(64);
  const expected = {
    records: [
      {
        archiveSha256: 'b'.repeat(64),
        archiveBytes: '9007199254740993',
        registeredAt: '2026-12-27T00:00:00.000000Z',
        formatVersion: 3,
        postgresMajor: 16,
        moduleCount: 70,
        objectCount: 0
      }
    ],
    nextAfter: null,
    schedule: null,
    outstanding: null,
    observedEpoch: '1798329600',
    dueEpoch: null,
    captureAuthorized: false,
    restoreAuthorized: false
  };
  const api = connect(async (query, variables, token, tenant, opts) => {
    assert.equal(
      query.trim(),
      readFileSync(
        new URL(
          '../../../../../crates/modules/rustok-backup/contracts/graphql/overview.graphql',
          import.meta.url
        ),
        'utf8'
      ).trim()
    );
    assert.deepEqual(variables, { after: cursor, limit: 25 });
    assert.equal(token, undefined);
    assert.equal(tenant, scope.tenantSlug);
    assert.deepEqual(opts, {
      tenantId: scope.tenantId,
      expectedSessionId: scope.expectedSessionId
    });
    return { backupOverview: expected };
  });
  assert.deepEqual(await api.getOverview(scope, cursor), expected);
});

test('maps permission refusal and store failure without leaking the original message', async () => {
  for (const [code, message] of [
    ['PERMISSION_DENIED', 'forbidden'],
    ['BAD_USER_INPUT', 'invalid'],
    ['INTERNAL_ERROR', 'unavailable']
  ]) {
    const api = connect(async () => {
      throw new GraphqlError(code);
    });
    await assert.rejects(api.getOverview(scope, null), { message });
  }
  const api = connect(async () => ({
    backupOverview: {
      records: [],
      captureAuthorized: true,
      restoreAuthorized: false
    }
  }));
  await assert.rejects(api.getOverview(scope, null), {
    message: 'unavailable'
  });
});

test('schedule management transports exact owner documents and rejects altered receipts', async () => {
  const request = {
    requestId: '00000000-0000-0000-0000-000000000001',
    expectedRevision: '9007199254740993',
    enabled: true,
    firstDueEpoch: '1798329600',
    intervalHours: 24,
    vaultId: '00000000-0000-0000-0000-000000000002'
  };
  const schedule = {
    revision: '9007199254740994',
    enabled: true,
    firstDueEpoch: request.firstDueEpoch,
    intervalHours: 24,
    vaultId: request.vaultId
  };
  const settings = {
    schedule,
    observedEpoch: '1798326000',
    enrolledVaultIds: [request.vaultId],
    captureAuthorized: false,
    restoreAuthorized: false
  };
  const receipt = {
    requestId: request.requestId,
    schedule,
    captureAuthorized: false,
    restoreAuthorized: false
  };
  const document = (name) =>
    readFileSync(
      new URL(
        '../../../../../crates/modules/rustok-backup/contracts/graphql/' +
          name +
          '.graphql',
        import.meta.url
      ),
      'utf8'
    ).trim();
  const api = connect(async (query, variables, token, tenant, opts) => {
    assert.equal(token, undefined);
    assert.equal(tenant, scope.tenantSlug);
    assert.equal(opts.expectedSessionId, scope.expectedSessionId);
    if (query.trim() === document('schedule-settings')) {
      assert.deepEqual(variables, {});
      return { backupScheduleSettings: settings };
    }
    assert.equal(query.trim(), document('change-schedule'));
    assert.deepEqual(variables, { input: request });
    return { backupChangeSchedule: receipt };
  });
  assert.deepEqual(await api.getScheduleSettings(scope), settings);
  assert.deepEqual(await api.changeSchedule(scope, request), receipt);
  for (const altered of [
    { ...receipt, requestId: request.vaultId },
    { ...receipt, schedule: { ...schedule, revision: '9007199254740995' } },
    { ...receipt, captureAuthorized: true }
  ]) {
    const api = connect(async () => ({ backupChangeSchedule: altered }));
    await assert.rejects(api.changeSchedule(scope, request), {
      message: 'unavailable'
    });
  }
  const partial = connect(async () => ({
    backupScheduleSettings: { ...settings, enrolledVaultIds: [] }
  }));
  await assert.rejects(partial.getScheduleSettings(scope), {
    message: 'unavailable'
  });
  for (const [code, message] of [
    ['PERMISSION_DENIED', 'forbidden'],
    ['BAD_USER_INPUT', 'invalid'],
    ['CONFLICT', 'conflict'],
    ['INTERNAL_ERROR', 'unavailable']
  ]) {
    const api = connect(async () => {
      throw new GraphqlError(code);
    });
    await assert.rejects(api.changeSchedule(scope, request), { message });
  }
});

test('schedule draft uses UTC, rejects invalid or retroactive dates and retains reviewed identity', () => {
  const source = readFileSync(
    new URL('./model/schedule.ts', import.meta.url),
    'utf8'
  );
  const exports = {};
  compileFunction(
    stripTypeScriptTypes(source.replaceAll('export ', '')) +
      '\nObject.assign(exports,{scheduleDraft,reviewedChange,draftFromChange});',
    ['exports']
  )(exports);
  const settings = {
    schedule: null,
    observedEpoch: '1798326000',
    enrolledVaultIds: ['00000000-0000-0000-0000-000000000002'],
    captureAuthorized: false,
    restoreAuthorized: false
  };
  const draft = { ...exports.scheduleDraft(settings), enabled: true };
  const request = exports.reviewedChange(
    settings,
    draft,
    '00000000-0000-0000-0000-000000000001'
  );
  assert.equal(request.firstDueEpoch, '1798329600');
  assert.equal(request.expectedRevision, '0');
  assert.deepEqual(exports.draftFromChange(request), draft);
  for (const bad of [
    { ...draft, firstDueUtc: '2026-02-30T12:00:00' },
    { ...draft, firstDueUtc: '2026-01-01T00:00:00' },
    { ...draft, interval: '169' },
    { ...draft, vaultId: '' }
  ])
    assert.equal(
      exports.reviewedChange(settings, bad, request.requestId),
      null
    );
});
