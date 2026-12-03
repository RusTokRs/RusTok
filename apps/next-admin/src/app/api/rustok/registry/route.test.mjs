import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import { isSameOriginRequest } from '../../../../shared/api/auth-session.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./[...operation]/route.ts', import.meta.url), 'utf8')
    .replace(/^import[\s\S]+?;\n/gm, '')
    .replaceAll('export const ', 'const ')
);

const scopeId = '11111111-1111-4111-8111-111111111111';
const requestId = 'rpr_' + 'a'.repeat(64);

function route() {
  const calls = [];
  const admissions = [];
  const run = compileFunction(source + '\nreturn { GET, POST };', [
    'isSameOriginRequest', 'gatewaySessionHeaders', 'readBoundedBody', 'MAX_BODY_BYTES',
    'RUSTOK_API_BASE_URL', 'fetch'
  ])(
    isSameOriginRequest,
    async (request, options) => {
      admissions.push({ request, options });
      if (request.headers.get('x-rustok-expected-session-id') !== scopeId) {
        return { error: { status: 409, code: 'SESSION_LINEAGE_MISMATCH', message: 'Scope changed' } };
      }
      return { headers: new Headers({ authorization: 'Bearer server-token' }) };
    },
    (request) => request.text(),
    1024,
    'https://rustok.example.test',
    async (url, init) => {
      calls.push({ url, init });
      return Response.json({ accepted: true }, { headers: { 'set-cookie': 'backend=ignored' } });
    }
  );
  return { ...run, calls, admissions };
}

function request(method, headers = {}) {
  return new Request('https://admin.example.test/api/rustok/registry/publish/' + requestId, {
    method,
    headers: {
      origin: 'https://admin.example.test',
      'x-rustok-expected-session-id': scopeId,
      ...(method === 'POST' && {
        'content-type': 'application/json',
        'idempotency-key': scopeId
      }),
      ...headers
    },
    body: method === 'POST' ? '{"dry_run":false}' : undefined
  });
}

function segments(...operation) {
  return { params: Promise.resolve({ operation }) };
}

test('registry writes forward only admitted server authority and the original replay key', async () => {
  const { POST, calls, admissions } = route();
  const response = await POST(
    request('POST', { authorization: 'Bearer supplied-by-browser' }),
    segments('publish', requestId, 'hold')
  );

  assert.equal(response.status, 200);
  assert.equal(response.headers.get('set-cookie'), null);
  assert.deepEqual(admissions[0].options, { requireSession: true });
  assert.equal(calls[0].url, 'https://rustok.example.test/v2/catalog/publish/' + requestId + '/hold');
  assert.equal(calls[0].init.headers.get('authorization'), 'Bearer server-token');
  assert.equal(calls[0].init.headers.get('idempotency-key'), scopeId);
  assert.equal(calls[0].init.body, '{"dry_run":false}');
  assert.equal(calls[0].init.redirect, 'error');
});

test('registry rejects origin, unlisted operations, invalid write keys and changed sessions', async () => {
  const { GET, POST, calls, admissions } = route();
  assert.equal((await GET(request('GET', { origin: 'https://other.example' }), segments('publish', requestId))).status, 403);
  assert.equal((await POST(request('POST'), segments('publish', requestId, 'stages'))).status, 404);
  assert.equal((await GET(request('GET'), segments('publish', '../outside'))).status, 404);
  assert.equal((await POST(request('POST', { 'idempotency-key': 'invalid' }), segments('publish', requestId, 'hold'))).status, 400);
  assert.equal((await GET(request('GET', { 'x-rustok-expected-session-id': 'changed' }), segments('publish', requestId))).status, 409);
  assert.equal(admissions.length, 1);
  assert.equal(calls.length, 0);
});
