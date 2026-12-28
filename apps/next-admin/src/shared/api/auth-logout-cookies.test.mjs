import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire, stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import { Auth } from '@auth/core';
import { encode } from '@auth/core/jwt';
import { withoutAuthJsSessionCookieWrites } from './auth-session.ts';

// The real locked NextRequest / NextResponse implementations are intentional:
// a mock that keeps the empty value and zero Max-Age would hide the regression.
const { NextRequest, NextResponse } = createRequire(import.meta.url)(
  'next/server'
);
const source = stripTypeScriptTypes(
  readFileSync(new URL('./auth-logout-cookies.ts', import.meta.url), 'utf8')
    .replace(/^import[\s\S]+?;\n/gm, '')
    .replace(/\bexport (?=async function )/g, ''),
  { mode: 'transform' }
);
const prepare = compileFunction(
  source + '\nreturn prepareAuthJsLogoutCookies;',
  ['NextRequest', 'NextResponse']
)(NextRequest, NextResponse);

const origin = 'http://127.0.0.1:3517';
const first = 'authjs.session-token.0';
const second = 'authjs.session-token.1';
const csrf = 'authjs.csrf-token';
const deletion = (name) =>
  name + '=; Path=/; HttpOnly; Max-Age=0; SameSite=Lax';

function requestWithChunks(names = [first, second]) {
  return new Request(origin + '/api/auth/signout', {
    method: 'POST',
    headers: {
      cookie:
        names.map((name) => name + '=fixture').join('; ') +
        '; authjs.callback-url=fixture-old; unrelated=keep'
    }
  });
}

function handlers(directives) {
  return {
    async GET(request) {
      assert.equal(new URL(request.url).pathname, '/api/auth/csrf');
      return Response.json(
        { csrfToken: 'fixture-csrf' },
        {
          headers: {
            'set-cookie': csrf + '=fixture-csrf%7Cproof; Path=/; HttpOnly'
          }
        }
      );
    },
    async POST(request) {
      assert.equal(new URL(request.url).pathname, '/api/auth/signout');
      assert.equal(request.cookies.get(csrf)?.value, 'fixture-csrf|proof');
      const body = await request.formData();
      assert.equal(body.get('csrfToken'), 'fixture-csrf');
      assert.equal(body.get('callbackUrl'), origin + '/auth/sign-in');

      const headers = new Headers({ location: origin + '/auth/sign-in' });
      for (const directive of directives)
        headers.append('set-cookie', directive);
      return new Response(null, { status: 302, headers });
    }
  };
}

test('preserves the raw empty and zero-Max-Age expirations of existing Auth.js chunks', async () => {
  const secure = '__Secure-authjs.session-token';
  for (const names of [[first, second], [secure], ['authjs.session-token']]) {
    const expected = names.map(deletion);
    const directives = [
      ...expected,
      deletion('absent-session-chunk'),
      'authjs.callback-url=fixture; Path=/'
    ];
    const request = requestWithChunks(names);
    const originalCookies = request.headers.get('cookie');
    assert.deepEqual(await prepare(request, handlers(directives)), expected);
    assert.equal(request.headers.get('cookie'), originalCookies);
  }
});

test('refuses an incomplete or ambiguous expiration instead of emitting a partial batch', async () => {
  for (const directives of [
    [first + '=still-live; Path=/; Max-Age=0'],
    [deletion(first)],
    [deletion(first), second + '=still-live; Path=/; Max-Age=0'],
    [deletion(first), second + '=; Path=/; Max-Age=60'],
    [deletion(first), second + '=; Path=/; Max-Age=0; Max-Age=60'],
    [deletion(first), second + '=; Path=/'],
    [deletion(first), deletion(first)],
    [deletion('absent-session-chunk')]
  ]) {
    await assert.rejects(prepare(requestWithChunks(), handlers(directives)));
  }
});

test('locked Auth.js JWT reads cannot re-publish an identity after confirmed logout', async () => {
  const secret = 'disposable-auth-read-fixture-secret-not-a-production-key';
  for (const [host, name] of [
    ['http://localhost:3517', 'authjs.session-token'],
    ['https://localhost:3517', '__Secure-authjs.session-token']
  ]) {
    const token = await encode({
      token: { sub: 'fixture-identity', name: 'Fixture' },
      salt: name,
      secret,
      maxAge: 3600
    });
    const response = await Auth(
      new Request(host + '/api/auth/session', {
        headers: { cookie: name + '=' + token }
      }),
      {
        secret,
        trustHost: true,
        basePath: '/api/auth',
        providers: [],
        session: { strategy: 'jwt' }
      }
    );
    assert.equal(response.status, 200);
    // The real pinned Auth.js dependency renews the previously read JWT.
    // Keep the cookie values out of assertion diagnostics.
    const names = response.headers
      .getSetCookie()
      .map((field) => field.split('=', 1)[0]);
    assert.ok(names.includes(name));
    const snapshot = await response.clone().json();
    assert.equal(snapshot.user.name, 'Fixture');
    const delayed = withoutAuthJsSessionCookieWrites(response);
    const delayedNames = delayed.headers
      .getSetCookie()
      .map((field) => field.split('=', 1)[0]);
    assert.deepEqual(
      delayedNames,
      names.filter((cookieName) => cookieName !== name)
    );
    assert.deepEqual(await delayed.json(), snapshot);
  }
});

test('identity observation preserves non-session cookies and proxy redirect metadata', () => {
  const unrelated = 'locale=ru; Path=/; SameSite=Lax';
  const csrfDirective = 'authjs.csrf-token=fixture; Path=/; HttpOnly';
  const headers = new Headers({
    location: origin + '/auth/sign-in',
    'x-middleware-next': '1'
  });
  for (const field of [
    first + '=renewed; Path=/; HttpOnly',
    deletion(second),
    '__Secure-authjs.session-token=renewed; Path=/; Secure; HttpOnly',
    unrelated,
    csrfDirective
  ])
    headers.append('set-cookie', field);
  const response = new Response(null, { status: 307, headers });
  const filtered = withoutAuthJsSessionCookieWrites(response);
  assert.equal(filtered.status, 307);
  assert.equal(filtered.headers.get('location'), origin + '/auth/sign-in');
  assert.equal(filtered.headers.get('x-middleware-next'), '1');
  assert.deepEqual(filtered.headers.getSetCookie(), [unrelated, csrfDirective]);
  assert.equal(response.headers.getSetCookie().length, 5);
});
