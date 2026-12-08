import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import {
  confirmPasswordReset,
  PasswordResetRejectedError,
  PasswordResetUnconfirmedError
} from '../../../../shared/api/auth-lifecycle.ts';
import { isSameOriginRequest } from '../../../../shared/api/auth-session.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./route.ts', import.meta.url), 'utf8')
    .replace(/^import[\s\S]+?;\n/gm, '')
    .replace(/\bexport (?=const |async function )/g, '')
);
const admin = 'https://admin.example.test';
const api = 'https://rustok.example.test';

function lifecyclePost(fetch) {
  return compileFunction(source + '\nreturn POST;', [
    'isSameOriginRequest',
    'readBoundedBody',
    'RUSTOK_API_BASE_URL',
    'fetch'
  ])(
    isSameOriginRequest,
    (request) => request.text(),
    api,
    fetch
  );
}

async function confirm(ownerResponse) {
  const calls = [];
  const post = lifecyclePost(async (url, init) => {
    calls.push({ url, headers: new Headers(init.headers) });
    return ownerResponse();
  });

  let gateway;
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    const headers = new Headers(init.headers);
    headers.set('origin', admin);
    headers.set('cookie', 'authjs.session-token=unrelated-browser-session');
    const response = await post(
      new Request(new URL(url, admin), { ...init, headers })
    );
    gateway = response.clone();
    return response;
  };
  let error;
  try {
    await confirmPasswordReset('demo', 'synthetic-token', 'synthetic-password');
  } catch (caught) {
    error = caught;
  } finally {
    globalThis.fetch = originalFetch;
  }

  assert.equal(calls.length, 1, 'not automatically replayed');
  assert.equal(calls[0].url, api + '/api/auth/reset/confirm');
  assert.equal(calls[0].headers.get('cookie'), null);
  assert.equal(gateway.headers.get('cache-control'), 'no-store');
  assert.deepEqual(gateway.headers.getSetCookie(), []);
  return { gateway, error };
}

test('a confirmed password reset does not modify the browser session', async () => {
  const { gateway, error } = await confirm(() =>
    Response.json(
      { status: 'ok' },
      { headers: { 'set-cookie': 'owner-cookie=not-for-the-browser' } }
    )
  );
  assert.equal(error, undefined);
  assert.equal(gateway.status, 200);
  assert.deepEqual(await gateway.json(), { status: 'ok' });
});

test('lost, partial or malformed reset acknowledgements remain unconfirmed', async () => {
  const lost = () => {
    throw new TypeError('connection closed');
  };
  const cases = [
    [lost, 503],
    [() => new Response(null, { status: 408 }), 503],
    [() => new Response(null, { status: 500 }), 503],
    [() => Response.json({ status: 'ok' }, { status: 202 }), 502],
    [() => new Response(null, { status: 204 }), 502],
    [() => new Response('not JSON', { status: 200 }), 502],
    [() => Response.json({ status: 'pending' }), 502]
  ];

  for (const [response, status] of cases) {
    const { gateway, error } = await confirm(response);
    assert.equal(gateway.status, status);
    assert.ok(error instanceof PasswordResetUnconfirmedError);
    assert.deepEqual(await gateway.json(), {
      status: 'unconfirmed',
      code: 'PASSWORD_RESET_UNCONFIRMED'
    });
  }
});

test('a definitive reset rejection remains distinct from an unconfirmed outcome', async () => {
  const { gateway, error } = await confirm(
    () => new Response(null, { status: 401 })
  );
  assert.equal(gateway.status, 401);
  assert.ok(error instanceof Error);
  assert.ok(!(error instanceof PasswordResetUnconfirmedError));
  assert.deepEqual(await gateway.json(), {
    status: 'rejected',
    code: 'TOKEN_REJECTED'
  });
});

test('a browser transport failure cannot confirm or replay the reset', async () => {
  const originalFetch = globalThis.fetch;
  let sends = 0;
  globalThis.fetch = async () => {
    sends += 1;
    throw new TypeError('connection closed');
  };
  try {
    await assert.rejects(
      confirmPasswordReset('demo', 'synthetic-token', 'synthetic-password'),
      PasswordResetUnconfirmedError
    );
    assert.equal(sends, 1);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('public lifecycle operations require an exact HTTP 200 acknowledgement', async () => {
  const operations = [
    { action: 'request-verification', email: 'person@example.test' },
    { action: 'confirm-verification', token: 'synthetic-token' },
    { action: 'request-password-reset', email: 'person@example.test' }
  ];
  for (const operation of operations) {
    for (const [ownerStatus, expectedStatus] of [[200, 200], [202, 502]]) {
      const post = lifecyclePost(async () =>
        Response.json({ status: 'ok' }, { status: ownerStatus })
      );
      const response = await post(
        new Request(admin + '/api/rustok/auth-lifecycle', {
          method: 'POST',
          headers: { origin: admin, 'content-type': 'application/json' },
          body: JSON.stringify({ ...operation, tenantSlug: 'demo' })
        })
      );
      assert.equal(response.status, expectedStatus, operation.action);
      assert.equal(response.headers.get('cache-control'), 'no-store');
      assert.deepEqual(
        await response.json(),
        ownerStatus === 200
          ? { status: 'ok' }
          : { status: 'rejected', code: 'INVALID_AUTH_RESPONSE' }
      );
    }
  }
});


test('password reset exposes terminal token rejection and retryable rate limits separately', async () => {
  for (const [status, reason] of [[401, 'unusable-token'], [429, 'rate-limited']]) {
    const { error } = await confirm(() => Response.json({}, { status }));
    assert.ok(error instanceof PasswordResetRejectedError);
    assert.equal(error.reason, reason);
  }
});
