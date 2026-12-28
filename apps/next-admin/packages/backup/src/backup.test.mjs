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
      '\nObject.assign(exports, { OVERVIEW_QUERY, getOverview, getScheduleSettings, changeSchedule, getManualSettings, requestManualCapture, getManualStatus, cancelManualCapture, validManualId, getRestoreReview });',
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

test('manual capture calls exact owner operations and rejects forged status', async () => {
  const request = {
    requestId: '00000000-0000-0000-0000-000000000001',
    vaultId: '00000000-0000-0000-0000-000000000002'
  };
  const settings = {
    vaultId: request.vaultId,
    captureAuthorized: false,
    restoreAuthorized: false
  };
  const pending = {
    ...request,
    acceptedEpoch: '1000',
    expiresEpoch: '1300',
    state: 'PENDING',
    resolvedEpoch: null,
    claimId: null,
    claimedEpoch: null,
    archiveSha256: null,
    captureAuthorized: false,
    restoreAuthorized: false
  };
  const cancelled = { ...pending, state: 'CANCELLED', resolvedEpoch: '1100' };
  const doc = (name) =>
    readFileSync(
      new URL(
        '../../../../../crates/modules/rustok-backup/contracts/graphql/manual-capture-' +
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
    if (query.trim() === doc('settings')) {
      assert.deepEqual(variables, {});
      return { backupManualCaptureSettings: settings };
    }
    if (query.trim() === doc('request')) {
      assert.deepEqual(variables, { input: request });
      return { backupRequestCapture: pending };
    }
    if (query.trim() === doc('status')) {
      assert.deepEqual(variables, { requestId: request.requestId });
      return { backupManualCaptureStatus: pending };
    }
    assert.equal(query.trim(), doc('cancel'));
    assert.deepEqual(variables, { requestId: request.requestId });
    return { backupCancelCapture: cancelled };
  });
  assert.deepEqual(await api.getManualSettings(scope), settings);
  assert.deepEqual(await api.requestManualCapture(scope, request), pending);
  assert.deepEqual(
    await api.getManualStatus(scope, request.requestId, request.vaultId),
    pending
  );
  assert.deepEqual(
    await api.cancelManualCapture(scope, request.requestId, request.vaultId),
    cancelled
  );
  const claim = '00000000-0000-0000-0000-000000000003';
  const published = {
    ...pending,
    state: 'PUBLISHED',
    claimId: claim,
    claimedEpoch: '1100',
    archiveSha256: 'a'.repeat(64)
  };
  assert.deepEqual(
    await connect(async () => ({
      backupManualCaptureStatus: published
    })).getManualStatus(scope, request.requestId, request.vaultId),
    published
  );
  for (const wrong of [
    { ...published, requestId: claim },
    { ...published, vaultId: claim },
    { ...published, expiresEpoch: '1301' },
    { ...published, archiveSha256: null },
    { ...published, archiveSha256: undefined },
    { ...published, claimedEpoch: '1300' },
    { ...published, captureAuthorized: true },
    { ...published, claimId: null }
  ]) {
    await assert.rejects(
      connect(async () => ({
        backupManualCaptureStatus: wrong
      })).getManualStatus(scope, request.requestId, request.vaultId),
      { message: 'unavailable' }
    );
  }
  await assert.rejects(
    connect(async () => ({ backupCancelCapture: pending })).cancelManualCapture(
      scope,
      request.requestId
    ),
    { message: 'unavailable' }
  );
  for (const [code, message] of [
    ['PERMISSION_DENIED', 'forbidden'],
    ['BAD_USER_INPUT', 'invalid'],
    ['NOT_FOUND', 'not-found'],
    ['CONFLICT', 'conflict'],
    ['INTERNAL_ERROR', 'unavailable']
  ]) {
    await assert.rejects(
      connect(async () => {
        throw new GraphqlError(code);
      }).getManualStatus(scope, request.requestId),
      { message }
    );
  }
});

test('manual capture model retains uncertain identity and only unlocks terminal result', () => {
  const source = readFileSync(
    new URL('./model/manual.ts', import.meta.url),
    'utf8'
  );
  const exports = {};
  const { validManualId } = connect(async () => {
    throw new Error('no transport');
  });
  compileFunction(
    stripTypeScriptTypes(
      source
        .replace(/import\s*\{[\s\S]*?\}\s*from '\.\.\/api\/backup';/, '')
        .replaceAll('export ', '')
    ) +
      '\nObject.assign(exports,{emptyManualView,canEditManual,editManual,manualId,canSubmitManual,canCancelManual,beginManual,acceptManualStatus,failManual});',
    ['validManualId', 'exports']
  )(validManualId, exports);
  const id = '00000000-0000-0000-0000-000000000001',
    vault = '00000000-0000-0000-0000-000000000002',
    other = '00000000-0000-0000-0000-000000000003';
  let view = {
    ...exports.emptyManualView(),
    settings: {
      vaultId: vault,
      captureAuthorized: false,
      restoreAuthorized: false
    }
  };
  const initial = exports.beginManual(view, 'submit', id);
  view = exports.failManual(initial.view, initial.operation, 'unavailable');
  assert.equal(exports.canEditManual(view), false);
  assert.equal(exports.editManual(view, '').input, id);
  const retry = exports.beginManual(view, 'submit', other);
  assert.deepEqual(retry.operation, {
    kind: 'submit',
    request: { requestId: id, vaultId: vault },
    retry: true
  });
  view = exports.failManual(retry.view, retry.operation, 'conflict');
  assert.ok(view.attempt);
  const pending = {
    requestId: id,
    vaultId: vault,
    acceptedEpoch: '1000',
    expiresEpoch: '1300',
    state: 'PENDING',
    resolvedEpoch: null,
    claimId: null,
    claimedEpoch: null,
    archiveSha256: null,
    captureAuthorized: false,
    restoreAuthorized: false
  };
  view = exports.acceptManualStatus(view, pending);
  assert.equal(exports.canSubmitManual(view), false);
  assert.equal(exports.canCancelManual(view), true);
  const cancellation = exports.beginManual(view, 'cancel', '');
  view = exports.failManual(
    cancellation.view,
    cancellation.operation,
    'unavailable'
  );
  assert.equal(exports.canCancelManual(view), false);
  assert.equal(exports.canEditManual(view), false);
  view = exports.acceptManualStatus(view, {
    ...pending,
    state: 'CANCELLED',
    resolvedEpoch: '1100'
  });
  assert.equal(exports.canEditManual(view), true);
  assert.throws(() => exports.acceptManualStatus(view, pending), {
    message: 'unavailable'
  });
  assert.equal(exports.canSubmitManual(exports.editManual(view, '')), true);
});

test('restore review is read only, exact, and rejects contradictory or incomplete data', async () => {
  const sha = 'a'.repeat(64);
  const row = {
    slug: 'backup',
    sourceAlwaysOn: true,
    sourceDefaultEnabled: true,
    sourceDeclaredVersion: '^0.1',
    sourceRegistryVersion: null,
    targetAlwaysOn: true,
    targetRegistryVersion: '0.2.0',
    versionRelation: 'UNKNOWN_SOURCE'
  };
  const optional = {
    slug: 'business_plus',
    sourceAlwaysOn: false,
    sourceDefaultEnabled: true,
    sourceDeclaredVersion: null,
    sourceRegistryVersion: '0.1.0',
    targetAlwaysOn: null,
    targetRegistryVersion: null,
    versionRelation: 'NOT_COMPARABLE'
  };
  const extra = {
    slug: 'extra',
    sourceAlwaysOn: null,
    sourceDefaultEnabled: null,
    sourceDeclaredVersion: null,
    sourceRegistryVersion: null,
    targetAlwaysOn: false,
    targetRegistryVersion: '0.1.0',
    versionRelation: 'NOT_COMPARABLE'
  };
  const expected = {
    archiveSha256: sha,
    sourceCompositionSha256: 'b'.repeat(64),
    migrationJournalSha256: 'c'.repeat(64),
    migrationCount: 5,
    modules: [row, optional, extra],
    membershipComplete: false,
    migrationCompatibilityVerified: false,
    restoreAuthorized: false
  };
  const api = connect(async (query, variables, token, tenant, opts) => {
    assert.equal(
      query.trim(),
      readFileSync(
        new URL(
          '../../../../../crates/modules/rustok-backup/contracts/graphql/restore-review.graphql',
          import.meta.url
        ),
        'utf8'
      ).trim()
    );
    assert.deepEqual(variables, { archiveSha256: sha });
    assert.equal(token, undefined);
    assert.equal(tenant, scope.tenantSlug);
    assert.deepEqual(opts, {
      tenantId: scope.tenantId,
      expectedSessionId: scope.expectedSessionId
    });
    return { backupRestoreReview: expected };
  });
  assert.deepEqual(await api.getRestoreReview(scope, sha), expected);
  const malformed = [
    { ...expected, archiveSha256: 'd'.repeat(64) },
    { ...expected, restoreAuthorized: true },
    { ...expected, migrationCompatibilityVerified: true },
    { ...expected, membershipComplete: true },
    { ...expected, archiveSha256: sha + '\n' },
    { ...expected, unexpected: true },
    {
      ...expected,
      modules: [{ ...row, sourceRegistryVersion: undefined }, optional, extra]
    },
    {
      ...expected,
      modules: [{ ...row, versionRelation: 'EQUAL' }, optional, extra]
    },
    { ...expected, modules: [optional, row, extra] }
  ];
  for (const backupRestoreReview of malformed) {
    await assert.rejects(
      connect(async () => ({ backupRestoreReview })).getRestoreReview(
        scope,
        sha
      ),
      { message: 'unavailable' }
    );
  }
  for (const [code, message] of [
    ['PERMISSION_DENIED', 'forbidden'],
    ['NOT_FOUND', 'not-found'],
    ['CONFLICT', 'passport-required'],
    ['INTERNAL_ERROR', 'unavailable']
  ]) {
    await assert.rejects(
      connect(async () => {
        throw new GraphqlError(code);
      }).getRestoreReview(scope, sha),
      { message }
    );
  }
  await assert.rejects(
    connect(async () =>
      assert.fail('invalid digest must not dispatch')
    ).getRestoreReview(scope, 'bad'),
    { message: 'invalid' }
  );
});
