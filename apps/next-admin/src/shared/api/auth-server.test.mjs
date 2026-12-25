import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import * as session from './auth-session.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./auth-server.ts', import.meta.url), 'utf8')
    .replace(/^import[\s\S]+?;\n/gm, '')
    .replace(/\bexport (?=interface |class |async function |function )/g, ''),
  { mode: 'transform' }
);

const credential = { token: 'a1'.repeat(32), retrySeed: 'b2'.repeat(32) };
const scope = [
  'demo',
  'a1111111-1111-4111-8111-111111111111',
  'a2222222-2222-4222-8222-222222222222'
];

function upstream(fetch, platform = {}) {
  const bindings = { ...session, fetch, ...platform };
  return compileFunction(
    source +
      '\nreturn { fetchLoginTenant, createRustokSession, refreshRustokSession, revokeRustokSession, persistRustokSessionCookies };',
    Object.keys(bindings)
  )(...Object.values(bindings));
}

test('login discovery never forwards cookies or a selector and rejects ambiguous responses', async () => {
  for (const [body, expected] of [
    [{ mode: 'select' }, { mode: 'select' }],
    [
      { mode: 'fixed', slug: 'my-site' },
      { mode: 'fixed', slug: 'my-site' }
    ],
    [{ mode: 'select', slug: 'other' }, null],
    [{ mode: 'fixed' }, null],
    [{ mode: 'fixed', slug: ' ' }, null],
    [{ mode: 'unknown' }, null]
  ]) {
    let request;
    const owner = upstream(async (url, options) => {
      request = { url, options };
      return Response.json(body);
    });
    const binding = await owner.fetchLoginTenant();
    assert.equal(new URL(request.url).pathname, '/api/auth/login-options');
    assert.equal(request.options.cache, 'no-store');
    assert.equal(request.options.redirect, 'error');
    assert.equal(request.options.headers, undefined);
    assert.deepEqual(binding, expected);
  }
  for (const response of [
    new Response(null, { status: 503 }),
    new Response('{')
  ]) {
    assert.equal(await upstream(async () => response).fetchLoginTenant(), null);
  }
});

test('login and registration do not consume provisional session receipts', async () => {
  for (const action of ['login', 'register']) {
    let calls = 0;
    let bodyReads = 0;
    const owner = upstream(async () => {
      calls++;
      return {
        status: 202,
        ok: true,
        async json() {
          bodyReads++;
          return {};
        }
      };
    });
    await assert.rejects(
      owner.createRustokSession({
        action,
        email: 'person@example.test',
        password: 'test-only',
        tenantSlug: scope[0],
        request: new Request('https://admin.example.test')
      }),
      { name: 'RustokSessionError', status: 502, outcome: 'unknown' }
    );
    assert.equal(calls, 1);
    assert.equal(bodyReads, 0);
  }
});

test('credential requests distinguish owner refusal from an interrupted receipt without replay', async () => {
  for (const [status, outcome] of [
    [401, 'rejected'],
    [429, 'rejected'],
    [499, 'unknown']
  ]) {
    let calls = 0;
    const owner = upstream(async () => {
      calls++;
      return new Response(null, { status });
    });
    await assert.rejects(
      owner.createRustokSession({
        action: 'login',
        email: 'person@example.test',
        password: 'test-only',
        tenantSlug: scope[0],
        request: new Request('https://admin.example.test')
      }),
      { status, outcome }
    );
    assert.equal(calls, 1);
  }
});

test('ambiguous refresh repeats only the original proof and never retries a rejection', async () => {
  for (const [status, calls, outcome] of [
    [408, 2, 'unknown'],
    [499, 2, 'unknown'],
    [429, 1, 'rejected']
  ]) {
    const attempts = [];
    const owner = upstream(async (_url, init) => {
      attempts.push(Object.fromEntries(new Headers(init.headers)));
      return new Response(null, { status });
    });
    await assert.rejects(owner.refreshRustokSession(credential, ...scope), {
      status,
      outcome
    });
    assert.equal(attempts.length, calls);
    assert.equal(attempts[0]['x-rustok-expected-session-id'], scope[1]);
    assert.equal(attempts[0]['x-tenant-id'], scope[2]);
    if (calls === 2) assert.deepEqual(attempts[0], attempts[1]);
  }
});

test('a provisional logout receipt cannot start browser cookie cleanup', async () => {
  const owner = upstream(async () =>
    Response.json({ status: 'ok' }, { status: 202 })
  );
  let cleanups = 0;
  const response = await session.handleConfirmedLogout(
    new Request('https://admin.example.test/api/auth/signout', {
      method: 'POST',
      headers: {
        origin: 'https://admin.example.test',
        'x-rustok-expected-session-id': scope[1]
      }
    }),
    {
      async readIdentity() {
        return {
          tenantSlug: scope[0],
          sessionId: scope[1],
          tenantId: scope[2]
        };
      },
      async readCookies() {
        return {
          accessToken: null,
          refreshCredential: credential,
          invalid: false
        };
      },
      revoke: owner.revokeRustokSession,
      async prepareCookieCleanup() {
        cleanups++;
        return ['placeholder=; Max-Age=0'];
      }
    }
  );
  assert.equal(response.status, 503);
  assert.equal(cleanups, 0);
  assert.deepEqual(response.headers.getSetCookie(), []);
});

const subject = 'a3333333-3333-4333-8333-333333333333';

function sessionReceipt(exp, expiresIn, refreshExpiresAtMs = 3_700_000) {
  const base64 = Buffer.from(
    JSON.stringify({
      grant_type: 'direct',
      session_id: scope[1],
      tenant_id: scope[2],
      sub: subject,
      exp
    })
  ).toString('base64url');
  return Response.json(
    {
      access_token: 'header.' + base64 + '.signature',
      expires_in: expiresIn,
      user: {
        id: subject,
        email: 'person@example.test',
        name: null,
        role: 'member',
        status: 'active',
        email_verification_required: false
      }
    },
    {
      headers: {
        'set-cookie':
          'rustok-session=' +
          session.encodeRustokRefreshCredential(credential) +
          '; Path=/api/auth/session; HttpOnly; Expires=' +
          new Date(refreshExpiresAtMs).toUTCString()
      }
    }
  );
}

function issueSession(owner) {
  return owner.createRustokSession({
    action: 'login',
    email: 'person@example.test',
    password: 'test-only',
    tenantSlug: scope[0],
    request: new Request('https://admin.example.test')
  });
}

test('session cookies keep their receipt deadlines through decoding and publication delays', async () => {
  let nowMs = 100_000;
  const writes = [];
  const owner = upstream(
    async () => {
      const response = sessionReceipt(220, 900);
      nowMs = 102_000;
      const decode = response.json.bind(response);
      response.json = async () => {
        nowMs = 105_000;
        return decode();
      };
      return response;
    },
    {
      Date: class extends Date {
        static now() {
          return nowMs;
        }
      },
      async cookies() {
        nowMs = 110_000;
        return { set: (...write) => writes.push(write) };
      }
    }
  );
  const issued = await issueSession(owner);
  assert.equal(issued.accessExpiresAtMs, 220_000);
  assert.equal(issued.refreshExpiresAtMs, 3_700_000);
  await owner.persistRustokSessionCookies(issued);
  assert.equal(writes.length, 2);
  assert.equal(writes[0][0], session.RUSTOK_SESSION_COOKIE_NAME);
  assert.equal(writes[0][2].expires.getTime(), 3_700_000);
  assert.equal(writes[0][2].maxAge, undefined);
  assert.equal(writes[1][0], session.RUSTOK_ACCESS_COOKIE_NAME);
  assert.equal(writes[1][2].expires.getTime(), 160_000);
  assert.equal(writes[1][2].maxAge, undefined);
});

test('invalid access expiry or expiry during publication cannot write cookies', async () => {
  let nowMs = 100_000;
  const writes = [];
  const platform = {
    Date: class extends Date {
      static now() {
        return nowMs;
      }
    },
    async cookies() {
      nowMs = 130_000;
      return { set: (...write) => writes.push(write) };
    }
  };
  await assert.rejects(
    issueSession(upstream(async () => sessionReceipt(100, 900), platform)),
    { status: 502, outcome: 'unknown' }
  );
  await assert.rejects(
    issueSession(
      upstream(async () => sessionReceipt(undefined, 900), platform)
    ),
    { status: 502, outcome: 'unknown' }
  );
  const owner = upstream(async () => sessionReceipt(220, 30), platform);
  const issued = await issueSession(owner);
  assert.equal(issued.accessExpiresAtMs, 130_000);
  await assert.rejects(owner.persistRustokSessionCookies(issued), {
    status: 502,
    outcome: 'unknown'
  });
  assert.deepEqual(writes, []);
});

test('expired refresh lifetime cannot publish an otherwise usable access cookie', async () => {
  let nowMs = 100_000;
  const writes = [];
  const owner = upstream(async () => sessionReceipt(220, 900, 130_000), {
    Date: class extends Date {
      static now() {
        return nowMs;
      }
    },
    async cookies() {
      nowMs = 130_000;
      return { set: (...write) => writes.push(write) };
    }
  });
  const issued = await issueSession(owner);
  assert.equal(issued.accessExpiresAtMs, 220_000);
  assert.equal(issued.refreshExpiresAtMs, 130_000);
  await assert.rejects(owner.persistRustokSessionCookies(issued), {
    status: 502,
    outcome: 'unknown'
  });
  assert.deepEqual(writes, []);
});
