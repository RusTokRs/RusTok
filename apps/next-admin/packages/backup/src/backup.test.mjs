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
    compiled + '\nObject.assign(exports, { OVERVIEW_QUERY, getOverview });',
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
