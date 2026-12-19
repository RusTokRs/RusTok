import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import {
  acceptInvite,
  confirmEmailVerification,
  confirmPasswordReset,
  AuthConfirmationRejectedError,
  AuthConfirmationUnconfirmedError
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
  ])(isSameOriginRequest, (request) => request.text(), api, fetch);
}

async function confirm(ownerResponse, operation = 'reset') {
  const calls = [];
  const post = lifecyclePost(async (url, init) => {
    calls.push({
      url,
      headers: new Headers(init.headers),
      body: JSON.parse(init.body)
    });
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
    if (operation === 'verify') {
      await confirmEmailVerification('demo', 'synthetic-token');
    } else if (operation === 'invite') {
      await acceptInvite(
        'demo',
        'synthetic-token',
        'synthetic-password',
        ' Invited Person '
      );
    } else {
      await confirmPasswordReset(
        'demo',
        'synthetic-token',
        'synthetic-password'
      );
    }
  } catch (caught) {
    error = caught;
  } finally {
    globalThis.fetch = originalFetch;
  }

  assert.equal(calls.length, 1, 'not automatically replayed');
  assert.equal(
    calls[0].url,
    api +
      '/api/auth/' +
      (operation === 'invite' ? 'invite/accept' : operation + '/confirm')
  );
  assert.equal(calls[0].headers.get('cookie'), null);
  assert.equal(gateway.headers.get('cache-control'), 'no-store');
  assert.deepEqual(gateway.headers.getSetCookie(), []);
  return { gateway, error, calls };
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
    assert.ok(error instanceof AuthConfirmationUnconfirmedError);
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
  assert.ok(!(error instanceof AuthConfirmationUnconfirmedError));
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
      AuthConfirmationUnconfirmedError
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
    for (const [ownerStatus, expectedStatus] of [
      [200, 200],
      [202, 502]
    ]) {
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
      const result = await response.json();
      if (ownerStatus === 200) {
        assert.deepEqual(result, { status: 'ok' });
      } else if (operation.action === 'confirm-verification') {
        // A non-final owner response does not prove that a one-time token
        // was rejected, and it must not acknowledge the write as successful.
        assert.deepEqual(result, {
          status: 'unconfirmed',
          code: 'EMAIL_VERIFICATION_UNCONFIRMED'
        });
      } else {
        assert.deepEqual(result, {
          status: 'rejected',
          code: 'INVALID_AUTH_RESPONSE'
        });
      }
    }
  }
});

test('password reset exposes terminal token rejection and retryable rate limits separately', async () => {
  for (const [status, reason] of [
    [401, 'unusable-token'],
    [429, 'rate-limited']
  ]) {
    const { error } = await confirm(() => Response.json({}, { status }));
    assert.ok(error instanceof AuthConfirmationRejectedError);
    assert.equal(error.reason, reason);
  }
});

test('verification confirms only an exact owner acknowledgement', async () => {
  const ok = await confirm(() => Response.json({ status: 'ok' }), 'verify');
  assert.equal(ok.error, undefined);
  const rejected = await confirm(
    () => new Response(null, { status: 401 }),
    'verify'
  );
  assert.ok(rejected.error instanceof AuthConfirmationRejectedError);
  assert.equal(rejected.error.reason, 'unusable-token');

  for (const owner of [
    () => new Response(null, { status: 202 }),
    () => new Response(null, { status: 408 }),
    () => new Response(null, { status: 499 }),
    () => new Response(null, { status: 503 }),
    () => Response.json({ status: 'pending' }),
    () => {
      throw new Error('connection lost');
    }
  ]) {
    const { gateway, error } = await confirm(owner, 'verify');
    assert.ok(error instanceof AuthConfirmationUnconfirmedError);
    assert.deepEqual(await gateway.json(), {
      status: 'unconfirmed',
      code: 'EMAIL_VERIFICATION_UNCONFIRMED'
    });
  }
});

test('invite acceptance projects only a positive receipt, never credentials or role data', async () => {
  const { gateway, error, calls } = await confirm(
    () =>
      Response.json(
        {
          status: 'ok',
          email: 'invited@example.test',
          role: 'member'
        },
        {
          headers: { 'set-cookie': 'owner-cookie=not-for-the-browser' }
        }
      ),
    'invite'
  );
  assert.equal(error, undefined);
  assert.equal(gateway.status, 200);
  assert.deepEqual(await gateway.json(), { status: 'ok' });
  assert.equal(calls[0].headers.get('authorization'), null);
  assert.deepEqual(calls[0].body, {
    token: 'synthetic-token',
    password: 'synthetic-password',
    name: 'Invited Person'
  });
});

test('missing, incomplete or lost invite receipts do not confirm or replay acceptance', async () => {
  for (const owner of [
    () => Response.json({ status: 'ok' }),
    () => Response.json({ status: 'ok', email: '  ' }),
    () =>
      Response.json(
        { status: 'ok', email: 'invited@example.test' },
        { status: 202 }
      ),
    () => new Response(null, { status: 499 }),
    () => {
      throw new TypeError('connection closed');
    }
  ]) {
    const { gateway, error } = await confirm(owner, 'invite');
    assert.ok(error instanceof AuthConfirmationUnconfirmedError);
    assert.deepEqual(await gateway.json(), {
      status: 'unconfirmed',
      code: 'INVITE_ACCEPTANCE_UNCONFIRMED'
    });
  }
});

test('an unusable invite is distinct from input or quota rejection', async () => {
  for (const [status, reason] of [
    [401, 'unusable-token'],
    [422, 'input'],
    [429, 'rate-limited']
  ]) {
    const { error } = await confirm(
      () => new Response(null, { status }),
      'invite'
    );
    assert.ok(error instanceof AuthConfirmationRejectedError);
    assert.equal(error.reason, reason);
  }
});
