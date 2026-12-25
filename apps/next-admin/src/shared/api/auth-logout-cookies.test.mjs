import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire, stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';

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
