import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ADMIN_SESSION_CHANGED,
  ADMIN_SESSION_STATE_HEADER,
  isAdminSessionReplacement,
  markAdminSessionAdmissionFailure,
  subscribeAdminSessionState
} from './auth-session.ts';
import {
  adminSignInDestination,
  adminSignInHref,
  isRustokAccessTokenExpiring,
  isSameOriginRequest,
  parseRustokSessionCookie,
  encodeRustokRefreshCredential,
  parseRustokRefreshCredential,
  parseRustokHostCookies,
  retryAmbiguousRefresh,
  isCanonicalSessionId,
  rustokDirectSessionClaims,
  matchesRustokDirectSession,
  matchesExpectedRustokSession,
  authRouteAction,
  handleConfirmedLogout,
  requestConfirmedLogout
} from './auth-session.ts';

const refreshToken = '0123456789abcdef'.repeat(4);
const retrySeed = 'b1'.repeat(32);
const envelope = refreshToken + '.' + retrySeed;
function jwt(exp) {
  return [
    'header',
    Buffer.from(JSON.stringify({ exp })).toString('base64url'),
    'signature'
  ].join('.');
}

const receiptTime = 100_000;
const ownerExpiry = 'Thu, 01 Jan 1970 01:01:40 GMT';
const setCookie =
  'rustok-session=' +
  envelope +
  '; Path=/api/auth/session; HttpOnly; Expires=' +
  ownerExpiry;

test('accepts one Auth refresh envelope with a canonical future expiry', () => {
  assert.deepEqual(parseRustokSessionCookie([setCookie], receiptTime), {
    credential: { token: refreshToken, retrySeed },
    expiresAtMs: 3_700_000
  });
  assert.equal(
    parseRustokSessionCookie([setCookie], 110_000).expiresAtMs,
    3_700_000
  );
  for (const fields of [
    [],
    [setCookie, setCookie],
    [setCookie, 'other=1'],
    ['other=' + envelope + '; Expires=' + ownerExpiry],
    ['rustok-session=bad; Expires=' + ownerExpiry],
    ['rustok-session=' + refreshToken + '; Expires=' + ownerExpiry],
    ['rustok-session=' + envelope + '; Max-Age=3600']
  ])
    assert.equal(parseRustokSessionCookie(fields, receiptTime), null);
  assert.equal(parseRustokSessionCookie([setCookie], 3_700_000), null);
});

test('refresh threshold treats malformed and near-expiry JWTs as expiring', () => {
  assert.equal(isRustokAccessTokenExpiring('bad', 1_000_000), true);
  assert.equal(isRustokAccessTokenExpiring(jwt(1060), 1_000_000), true);
  assert.equal(isRustokAccessTokenExpiring(jwt(1061), 1_000_000), false);
});

test('sign-in resumes the local dashboard route with its query intact', () => {
  const destination =
    '/dashboard/products?status=draft&filter=summer%20sale#details';
  const signIn = new URL(
    adminSignInHref(destination),
    'https://admin.example.test'
  );
  assert.equal(signIn.pathname, '/auth/sign-in');
  assert.equal(signIn.searchParams.get('callbackUrl'), destination);
  assert.equal(
    adminSignInDestination(signIn.searchParams.get('callbackUrl')),
    destination
  );
  assert.equal(
    adminSignInDestination('/dashboard/orders#details'),
    '/dashboard/orders#details'
  );
});

test('sign-in falls back for destinations outside the local dashboard', () => {
  for (const target of [
    null,
    '/dashboarding',
    '/auth/sign-in',
    '/dashboard/../api',
    'https://example.com/dashboard',
    '//example.com/dashboard'
  ])
    assert.equal(adminSignInDestination(target), '/dashboard');
});

test('BFF origin guard requires exact same origin', () => {
  const url = 'https://admin.example.test/api/rustok/graphql';
  assert.equal(
    isSameOriginRequest(url, 'https://admin.example.test', null),
    true
  );
  assert.equal(
    isSameOriginRequest(url, null, 'https://admin.example.test/dashboard'),
    true
  );
  assert.equal(isSameOriginRequest(url, 'https://attacker.test', null), false);
  assert.equal(isSameOriginRequest(url, null, null), false);
});

test('BFF credential envelope is canonical and does not accept bare or torn credentials', () => {
  const credential = { token: refreshToken, retrySeed: 'b1'.repeat(32) };
  const wire = encodeRustokRefreshCredential(credential);
  assert.deepEqual(parseRustokRefreshCredential(wire), credential);
  for (const value of [
    refreshToken,
    wire + '.extra',
    '0'.repeat(64) + '.' + credential.retrySeed,
    refreshToken + '.' + '0'.repeat(64),
    refreshToken + '.' + 'AB'.repeat(32),
    wire + '\n'
  ]) {
    assert.equal(parseRustokRefreshCredential(value), null);
  }
  assert.throws(() =>
    encodeRustokRefreshCredential({ token: refreshToken, retrySeed: 'bad' })
  );
});

test('the BFF relays the exact Auth-issued envelope across requests', () => {
  const issued = parseRustokSessionCookie([setCookie], receiptTime);
  assert.equal(encodeRustokRefreshCredential(issued.credential), envelope);
  const rotated = setCookie.replace(refreshToken, 'a2'.repeat(32));
  const next = parseRustokSessionCookie([rotated], receiptTime);
  assert.equal(next.credential.retrySeed, issued.credential.retrySeed);
  assert.notEqual(next.credential.token, issued.credential.token);
});

test('rejects ambiguous lifetimes and forgiving JavaScript date coercions', () => {
  for (const field of [
    setCookie + '; Max-Age=3600',
    setCookie + '; mAx-aGe = 3600',
    setCookie + '; Expires=' + ownerExpiry,
    setCookie + '; Expires',
    setCookie.replace('Thu', 'Fri'),
    setCookie.replace('01 Jan 1970', '30 Feb 1970'),
    setCookie.replace(ownerExpiry, '1970-01-01T01:01:40Z')
  ])
    assert.equal(parseRustokSessionCookie([field], receiptTime), null);
});

test('host cookie admission rejects duplicate names and orphan access credentials', () => {
  const credential = { token: refreshToken, retrySeed: 'b1'.repeat(32) };
  const wire = encodeRustokRefreshCredential(credential);
  const pair = 'rustok-session=' + wire;
  assert.deepEqual(parseRustokHostCookies(pair + '; rustok-access=access'), {
    accessToken: 'access',
    refreshCredential: credential,
    invalid: false
  });
  assert.equal(parseRustokHostCookies(null).invalid, false);
  assert.equal(parseRustokHostCookies(pair).invalid, false);
  for (const value of [
    pair + '; ' + pair,
    pair + '; rustok-access=a; rustok-access=b',
    'rustok-access=orphan',
    'rustok-session=' + refreshToken,
    pair + '; rustok-access=a,b',
    pair + '; rustok-access=a\x00b',
    pair + '; rustok-access=' + 'a'.repeat(16385)
  ]) {
    const result = parseRustokHostCookies(value);
    assert.equal(result.invalid, true);
    assert.equal(result.accessToken, null);
    assert.equal(result.refreshCredential, null);
  }
});

test('ambiguous refresh repeats once, never after confirmed rejection', async () => {
  let calls = 0;
  const ambiguous = new Error('unknown');
  const rejected = new Error('rejected');
  assert.equal(
    await retryAmbiguousRefresh(
      async () => {
        if (++calls === 1) throw ambiguous;
        return 'recovered';
      },
      (error) => error === ambiguous
    ),
    'recovered'
  );
  assert.equal(calls, 2);
  calls = 0;
  await assert.rejects(
    retryAmbiguousRefresh(
      async () => {
        calls++;
        throw rejected;
      },
      (error) => error === ambiguous
    ),
    (error) => error === rejected
  );
  assert.equal(calls, 1);
  calls = 0;
  await assert.rejects(
    retryAmbiguousRefresh(
      async () => {
        calls++;
        throw ambiguous;
      },
      (error) => error === ambiguous
    ),
    (error) => error === ambiguous
  );
  assert.equal(calls, 2);
});

test('direct access projection must match session, subject and tenant', () => {
  const sessionId = 'a1111111-1111-4111-8111-111111111111';
  const userId = 'b2222222-2222-4222-8222-222222222222';
  const tenantId = 'c3333333-3333-4333-8333-333333333333';
  const claims = {
    session_id: sessionId,
    sub: userId,
    tenant_id: tenantId,
    grant_type: 'direct'
  };
  const wire = (value) =>
    [
      'header',
      Buffer.from(JSON.stringify(value)).toString('base64url'),
      'signature'
    ].join('.');
  assert.deepEqual(rustokDirectSessionClaims(wire(claims)), {
    sessionId,
    userId,
    tenantId
  });
  assert.equal(
    matchesRustokDirectSession(wire(claims), sessionId, userId, tenantId),
    true
  );
  assert.equal(
    matchesRustokDirectSession(wire(claims), tenantId, userId, tenantId),
    false
  );
  assert.equal(
    matchesRustokDirectSession(wire(claims), sessionId, tenantId, tenantId),
    false
  );
  assert.equal(
    matchesRustokDirectSession(wire(claims), sessionId, userId, userId),
    false
  );
  for (const value of [
    '00000000-0000-0000-0000-000000000000',
    sessionId.toUpperCase(),
    sessionId + '\n',
    null
  ]) {
    assert.equal(isCanonicalSessionId(value), false);
    assert.equal(
      rustokDirectSessionClaims(wire({ ...claims, session_id: value })),
      null
    );
  }
  assert.equal(
    rustokDirectSessionClaims(
      wire({ ...claims, grant_type: 'client_credentials' })
    ),
    null
  );
});

test('generic Auth.js routes cannot bypass confirmed signout', () => {
  assert.equal(authRouteAction('GET', ['signout']), 'logout');
  assert.equal(authRouteAction('POST', ['signout']), 'logout');
  for (const segments of [
    ['signout', 'credentials'],
    ['SIGNOUT'],
    ['callback/credentials'],
    ['callback', 'other'],
    ['unknown']
  ]) {
    assert.equal(authRouteAction('POST', segments), 'reject');
  }
  for (const action of ['session', 'csrf', 'providers', 'signin', 'error']) {
    assert.equal(authRouteAction('GET', [action]), 'authjs');
  }
  assert.equal(authRouteAction('POST', ['callback', 'credentials']), 'authjs');
  assert.equal(authRouteAction('POST', ['session']), 'authjs');
});

const logoutSessionId = 'a1111111-1111-4111-8111-111111111111';
const logoutTenantId = 'b2222222-2222-4222-8222-222222222222';
function logoutRequest({
  origin = 'https://admin.example.test',
  expected = logoutSessionId,
  method = 'POST'
} = {}) {
  const headers = new Headers();
  if (origin !== null) headers.set('origin', origin);
  if (expected !== null) headers.set('x-rustok-expected-session-id', expected);
  return new Request('https://admin.example.test/api/auth/signout', {
    method,
    headers
  });
}
const stagedLogoutCookies = [
  'authjs.session-token.0=; Path=/; Max-Age=0; HttpOnly',
  'authjs.session-token.1=; Path=/; Max-Age=0; HttpOnly',
  'rustok-session=; Path=/api; Max-Age=0; HttpOnly',
  'rustok-access=; Path=/api/rustok; Max-Age=0; HttpOnly'
];

function logoutDependencies({
  revocationError,
  identity,
  invalid = false,
  missing = false,
  cleanupError = false,
  cleanupCookies = stagedLogoutCookies
} = {}) {
  const calls = [];
  return {
    calls,
    dependencies: {
      async readIdentity() {
        calls.push('identity');
        return identity === undefined
          ? {
              sessionId: logoutSessionId,
              tenantId: logoutTenantId,
              tenantSlug: 'shop'
            }
          : identity;
      },
      async readCookies() {
        calls.push('cookies');
        return {
          accessToken: null,
          refreshCredential: missing
            ? null
            : { token: refreshToken, retrySeed },
          invalid
        };
      },
      async revoke(credential, slug, id, tenantId) {
        calls.push('revoke');
        assert.deepEqual(credential, { token: refreshToken, retrySeed });
        assert.equal(slug, 'shop');
        assert.equal(id, logoutSessionId);
        assert.equal(tenantId, logoutTenantId);
        if (revocationError) throw revocationError;
      },
      async prepareCookieCleanup() {
        calls.push('prepare-cleanup');
        if (cleanupError) throw new Error('failed');
        return cleanupCookies;
      }
    }
  };
}
test('logout publishes all cookie expirations only after owner confirmation', async () => {
  const { calls, dependencies } = logoutDependencies();
  const response = await handleConfirmedLogout(logoutRequest(), dependencies);
  assert.equal(response.status, 200);
  assert.deepEqual(await response.json(), { status: 'ok' });
  assert.equal(response.headers.get('cache-control'), 'no-store');
  assert.deepEqual(response.headers.getSetCookie(), stagedLogoutCookies);
  assert.deepEqual(calls, ['identity', 'cookies', 'revoke', 'prepare-cleanup']);
});
test('logout rejects cross-origin, malformed, duplicate and stale intent before side effects', async () => {
  for (const [request, status] of [
    [logoutRequest({ origin: null }), 403],
    [logoutRequest({ origin: 'https://other.example.test' }), 403],
    [logoutRequest({ method: 'GET' }), 405],
    [logoutRequest({ expected: null }), 409],
    [
      logoutRequest({ expected: logoutSessionId + ', ' + logoutSessionId }),
      409
    ],
    [logoutRequest({ expected: logoutTenantId }), 409]
  ]) {
    const { calls, dependencies } = logoutDependencies();
    assert.equal(
      (await handleConfirmedLogout(request, dependencies)).status,
      status
    );
    assert.ok(!calls.includes('cookies') && !calls.includes('revoke'));
  }
});
test('a replaced logout lineage is announced without revoking or clearing its replacement', async () => {
  const { calls, dependencies } = logoutDependencies();
  const response = await handleConfirmedLogout(
    logoutRequest({ expected: logoutTenantId }),
    dependencies
  );
  assert.equal(response.status, 409);
  assert.equal(
    response.headers.get(ADMIN_SESSION_STATE_HEADER),
    ADMIN_SESSION_CHANGED
  );
  assert.deepEqual(await response.clone().json(), {
    status: 'rejected',
    code: 'SESSION_REPLACED'
  });
  assert.deepEqual(response.headers.getSetCookie(), []);
  assert.deepEqual(calls, ['identity']);

  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  globalThis.window = {};
  const old = [];
  const stop = subscribeAdminSessionState(logoutTenantId, (state) =>
    old.push(state)
  );
  const stopReplacement = subscribeAdminSessionState(logoutSessionId, () =>
    assert.fail('replacement notified')
  );
  try {
    await assert.rejects(
      requestConfirmedLogout(logoutTenantId, async () => response)
    );
    assert.deepEqual(old, [ADMIN_SESSION_CHANGED]);
  } finally {
    stop();
    stopReplacement();
    if (originalWindow)
      Object.defineProperty(globalThis, 'window', originalWindow);
    else delete globalThis.window;
  }
});

test('missing lineage or a generic conflict is not replacement evidence', () => {
  assert.ok(isAdminSessionReplacement(logoutSessionId, logoutTenantId));
  for (const actual of [null, 'bad', logoutSessionId]) {
    assert.equal(isAdminSessionReplacement(logoutSessionId, actual), false);
  }
  for (const [status, code, retryable] of [
    [409, 'SESSION_REFRESH_CONFLICT', false],
    [409, 'SESSION_REPLACED', true],
    [503, 'SESSION_REPLACED', false]
  ]) {
    const response = markAdminSessionAdmissionFailure(
      new Response(null, { status }),
      { code, retryable }
    );
    assert.equal(response.headers.get(ADMIN_SESSION_STATE_HEADER), null);
  }
});

test('unconfirmed or conflicting revocation never clears cookies and can be retried', async () => {
  for (const [error, status] of [
    [new Error('timeout'), 503],
    [{ status: 409 }, 409],
    [{ status: 429 }, 429]
  ]) {
    const { calls, dependencies } = logoutDependencies({
      revocationError: error
    });
    assert.equal(
      (await handleConfirmedLogout(logoutRequest(), dependencies)).status,
      status
    );
    assert.deepEqual(calls, ['identity', 'cookies', 'revoke']);
  }
  for (const options of [
    { missing: true },
    { invalid: true },
    { identity: null }
  ]) {
    const { calls, dependencies } = logoutDependencies(options);
    assert.equal(
      (await handleConfirmedLogout(logoutRequest(), dependencies)).status,
      409
    );
    assert.ok(!calls.includes('revoke'));
  }
});

test('failed cleanup preparation or serialization never emits a partial cookie batch', async () => {
  for (const options of [
    { cleanupError: true },
    { cleanupCookies: [] },
    { cleanupCookies: [stagedLogoutCookies[0], 'invalid\nheader'] }
  ]) {
    const { calls, dependencies } = logoutDependencies(options);
    const response = await handleConfirmedLogout(logoutRequest(), dependencies);
    assert.equal(response.status, 503);
    assert.deepEqual(await response.json(), {
      status: 'rejected',
      code: 'SESSION_LOGOUT_UNCONFIRMED'
    });
    assert.deepEqual(response.headers.getSetCookie(), []);
    assert.deepEqual(calls, [
      'identity',
      'cookies',
      'revoke',
      'prepare-cleanup'
    ]);
  }
});

test('browser logout sends a frozen lineage and requires explicit success', async () => {
  let calls = 0;
  await requestConfirmedLogout(logoutSessionId, async (url, init) => {
    calls++;
    assert.equal(url, '/api/auth/signout');
    assert.equal(init.method, 'POST');
    assert.equal(init.credentials, 'same-origin');
    assert.equal(init.mode, 'same-origin');
    assert.equal(init.cache, 'no-store');
    assert.equal(init.redirect, 'error');
    assert.equal(
      new Headers(init.headers).get('x-rustok-expected-session-id'),
      logoutSessionId
    );
    assert.ok(init.signal);
    return Response.json({ status: 'ok' });
  });
  assert.equal(calls, 1);
  await assert.rejects(
    requestConfirmedLogout(null, async () => {
      calls++;
      throw new Error('must not send');
    })
  );
  assert.equal(calls, 1);
  for (const response of [
    Response.json({ status: 'rejected' }, { status: 409 }),
    Response.json({ status: 'ok' }, { status: 503 }),
    Response.json({ url: '/auth/sign-in' }),
    new Response(null, { status: 204 }),
    new Response('<html>signed out</html>', { status: 200 }),
    Response.json({ status: 'pending' })
  ]) {
    await assert.rejects(
      requestConfirmedLogout(logoutSessionId, async () => response)
    );
  }
  await assert.rejects(
    requestConfirmedLogout(logoutSessionId, async () => {
      throw new Error('network outage');
    })
  );
});

test('explicit BFF session intent fails closed after account switch, logout or malformed header', () => {
  const first = '11111111-1111-4111-8111-111111111111';
  const second = '22222222-2222-4222-8222-222222222222';
  assert.equal(matchesExpectedRustokSession(first, first), true);
  assert.equal(matchesExpectedRustokSession(first, second), false);
  assert.equal(matchesExpectedRustokSession(first, null), false);
  assert.equal(matchesExpectedRustokSession(first + ',' + first, first), false);
  assert.equal(matchesExpectedRustokSession('', first), false);
  assert.equal(matchesExpectedRustokSession(null, first), true);
});


test('access projection and refresh envelope reject oversized wire values', () => {
  assert.equal(parseRustokRefreshCredential('a'.repeat(10000)), null);
  assert.equal(rustokDirectSessionClaims('a.' + 'a'.repeat(16384) + '.b'), null);
  assert.equal(isRustokAccessTokenExpiring('a.' + 'a'.repeat(16384) + '.b'), true);
});
