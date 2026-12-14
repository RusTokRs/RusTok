import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import {
  ADMIN_SESSION_SIGN_IN_REQUIRED,
  ADMIN_SESSION_STATE_HEADER,
  isSameOriginRequest,
  markAdminSessionAdmissionFailure
} from '../../../../shared/api/auth-session.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./[...operation]/route.ts', import.meta.url), 'utf8')
    .replace(/^import[\s\S]+?;\n/gm, '')
    .replaceAll('export const ', 'const ')
);

const scopeId = '11111111-1111-4111-8111-111111111111';
const requestId = 'rpr_' + 'a'.repeat(64);

function route({ failure, upstreamStatus = 200 } = {}) {
  const calls = [];
  const admissions = [];
  const run = compileFunction(source + '\nreturn { GET, POST };', [
    'isSameOriginRequest',
    'markAdminSessionAdmissionFailure',
    'gatewaySessionHeaders',
    'readBoundedBody',
    'MAX_BODY_BYTES',
    'RUSTOK_API_BASE_URL',
    'fetch'
  ])(
    isSameOriginRequest,
    markAdminSessionAdmissionFailure,
    async (request, options) => {
      admissions.push({ request, options });
      if (request.headers.get('x-rustok-expected-session-id') !== scopeId) {
        return {
          error: {
            status: 409,
            code: 'SESSION_LINEAGE_MISMATCH',
            message: 'Scope changed'
          }
        };
      }
      if (failure) return { error: failure };
      return { headers: new Headers({ authorization: 'Bearer server-token' }) };
    },
    (request) => request.text(),
    1024,
    'https://rustok.example.test',
    async (url, init) => {
      calls.push({ url, init });
      return Response.json(
        { accepted: upstreamStatus === 200 },
        {
          status: upstreamStatus,
          headers: {
            'set-cookie': 'backend=ignored',
            [ADMIN_SESSION_STATE_HEADER]: ADMIN_SESSION_SIGN_IN_REQUIRED
          }
        }
      );
    }
  );
  return { ...run, calls, admissions };
}

function request(method, headers = {}) {
  return new Request(
    'https://admin.example.test/api/rustok/registry/publish/' + requestId,
    {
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
    }
  );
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
  assert.equal(response.headers.get(ADMIN_SESSION_STATE_HEADER), null);
  assert.deepEqual(admissions[0].options, { requireSession: true });
  assert.equal(
    calls[0].url,
    'https://rustok.example.test/v2/catalog/publish/' + requestId + '/hold'
  );
  assert.equal(
    calls[0].init.headers.get('authorization'),
    'Bearer server-token'
  );
  assert.equal(calls[0].init.headers.get('idempotency-key'), scopeId);
  assert.equal(calls[0].init.body, '{"dry_run":false}');
  assert.equal(calls[0].init.redirect, 'error');
});

test('registry rejects origin, unlisted operations, invalid write keys and changed sessions', async () => {
  const { GET, POST, calls, admissions } = route();
  assert.equal(
    (
      await GET(
        request('GET', { origin: 'https://other.example' }),
        segments('publish', requestId)
      )
    ).status,
    403
  );
  assert.equal(
    (await POST(request('POST'), segments('publish', requestId, 'stages')))
      .status,
    404
  );
  assert.equal(
    (await GET(request('GET'), segments('publish', '../outside'))).status,
    404
  );
  assert.equal(
    (
      await POST(
        request('POST', { 'idempotency-key': 'invalid' }),
        segments('publish', requestId, 'hold')
      )
    ).status,
    400
  );
  assert.equal(
    (
      await GET(
        request('GET', { 'x-rustok-expected-session-id': 'changed' }),
        segments('publish', requestId)
      )
    ).status,
    409
  );
  assert.equal(admissions.length, 1);
  assert.equal(calls.length, 0);
});

test('registry marks only definitive gateway admission denial, not an upstream 401', async () => {
  const operation = segments('publish', requestId);
  const failure = {
    status: 401,
    code: 'UNAUTHORIZED',
    message: 'Sign in again',
    retryable: false
  };
  const local = route({ failure });
  const denied = await local.GET(request('GET'), operation);
  assert.equal(denied.status, 401);
  assert.equal(
    denied.headers.get(ADMIN_SESSION_STATE_HEADER),
    ADMIN_SESSION_SIGN_IN_REQUIRED
  );
  assert.equal(denied.headers.get('set-cookie'), null);
  assert.equal(local.calls.length, 0);

  const upstream = route({ upstreamStatus: 401 });
  const received = await upstream.GET(request('GET'), operation);
  assert.equal(received.status, 401);
  assert.equal(received.headers.get(ADMIN_SESSION_STATE_HEADER), null);
  assert.equal(upstream.calls.length, 1);
});
