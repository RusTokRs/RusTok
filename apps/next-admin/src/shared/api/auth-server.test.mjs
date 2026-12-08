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

function upstream(fetch) {
  const bindings = { ...session, fetch };
  return compileFunction(
    source + '\nreturn { createRustokSession, refreshRustokSession, revokeRustokSession };',
    Object.keys(bindings)
  )(...Object.values(bindings));
}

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

test('ambiguous refresh repeats only the original proof and never retries a rejection', async () => {
  for (const [status, calls, outcome] of [
    [408, 2, 'unknown'],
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
        return { tenantSlug: scope[0], sessionId: scope[1], tenantId: scope[2] };
      },
      async readCookies() {
        return { accessToken: null, refreshCredential: credential, invalid: false };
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
