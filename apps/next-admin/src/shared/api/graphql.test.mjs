import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ADMIN_SESSION_SIGN_IN_REQUIRED,
  ADMIN_SESSION_STATE_HEADER
} from './auth-session.ts';
import { AdminSignInRequiredError, graphqlRequest } from './graphql.ts';

const query =
  'query AdminScopeProbe($slug: String!) { scopeProbe(slug: $slug) }';

test('concurrent identical admin reads retain tenant, actor and locale isolation', async () => {
  const originalFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (_url, options) => {
    const headers = new Headers(options.headers);
    const scope = [
      headers.get('X-Tenant-Slug'),
      headers.get('X-Tenant-ID'),
      headers.get('Authorization'),
      headers.get('Accept-Language')
    ].join('|');
    calls.push({ scope, cache: options.cache });
    // All calls remain in flight while Apollo would normally deduplicate them.
    await new Promise((resolve) => setTimeout(resolve, 20));
    return new Response(JSON.stringify({ data: { scopeProbe: scope } }), {
      status: 200,
      headers: { 'Content-Type': 'application/json' }
    });
  };
  try {
    const inputs = [
      { token: 'actor-a', slug: 'tenant-a', id: 'id-a', locale: 'en' },
      { token: 'actor-a', slug: 'tenant-b', id: 'id-b', locale: 'en' },
      { token: 'actor-b', slug: 'tenant-a', id: 'id-a', locale: 'en' },
      { token: 'actor-a', slug: 'tenant-a', id: 'id-a', locale: 'ru' }
    ];
    const results = await Promise.all(
      inputs.map(({ token, slug, id, locale }) =>
        graphqlRequest(query, { slug: 'same-query' }, token, slug, {
          tenantId: id,
          locale,
          graphqlUrl: 'https://admin-scope-probe.invalid/api/graphql'
        })
      )
    );
    assert.equal(calls.length, inputs.length);
    for (const [index, input] of inputs.entries()) {
      const expected = `${input.slug}|${input.id}|Bearer ${input.token}|${input.locale}`;
      assert.equal(results[index].scopeProbe, expected);
      assert.equal(calls[index].scope, expected);
      assert.equal(calls[index].cache, 'no-store');
    }
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('partial GraphQL errors do not become successful policy results', async () => {
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async () =>
    new Response(
      JSON.stringify({
        data: { scopeProbe: 'partial' },
        errors: [
          { message: 'Permission denied', extensions: { code: 'FORBIDDEN' } }
        ]
      }),
      { status: 200, headers: { 'Content-Type': 'application/json' } }
    );
  try {
    await assert.rejects(
      graphqlRequest(query, { slug: 'same-query' }, 'token', 'tenant', {
        graphqlUrl: 'https://admin-partial-error.invalid/api/graphql'
      }),
      (error) => error.code === 'FORBIDDEN'
    );
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('browser GraphQL uses the cookie BFF and recognizes only its explicit sign-in signal', async () => {
  const originalFetch = globalThis.fetch;
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  let observed;
  let response;
  let sends = 0;
  globalThis.window = {};
  globalThis.fetch = async (url, options) => {
    sends += 1;
    observed = { url, headers: new Headers(options.headers) };
    return response;
  };

  function errorResponse(status, marker, redirected = false) {
    const headers = new Headers({ 'Content-Type': 'application/json' });
    if (marker) headers.set(ADMIN_SESSION_STATE_HEADER, marker);
    const reply = new Response(
      JSON.stringify({
        errors: [
          { message: 'Sign in again.', extensions: { code: 'UNAUTHORIZED' } }
        ]
      }),
      { status, headers }
    );
    if (redirected) Object.defineProperty(reply, 'redirected', { value: true });
    return reply;
  }

  const request = () =>
    graphqlRequest(query, { slug: 'x' }, 'unused-token', 'tenant-a', {
      graphqlUrl: 'https://not-the-browser-bff.invalid/graphql',
      expectedSessionId: '11111111-1111-4111-8111-111111111111'
    });

  try {
    response = Response.json({ data: { scopeProbe: 'browser' } });
    await request();
    assert.equal(observed.url, '/api/rustok/graphql');
    assert.equal(observed.headers.get('authorization'), null);
    assert.equal(observed.headers.get('x-tenant-id'), null);
    assert.equal(observed.headers.get('x-tenant-slug'), 'tenant-a');
    assert.equal(
      observed.headers.get('x-rustok-expected-session-id'),
      '11111111-1111-4111-8111-111111111111'
    );

    response = errorResponse(401, ADMIN_SESSION_SIGN_IN_REQUIRED);
    await assert.rejects(
      request,
      (error) =>
        error instanceof AdminSignInRequiredError &&
        error.outcome === 'rejected' &&
        error.retryable === false
    );

    const otherFailures = [
      [401, null],
      [401, 'other-state'],
      [401, ADMIN_SESSION_SIGN_IN_REQUIRED, true],
      [403, null],
      [409, null],
      [429, null],
      [503, ADMIN_SESSION_SIGN_IN_REQUIRED],
      [200, ADMIN_SESSION_SIGN_IN_REQUIRED]
    ];
    for (const [status, marker, redirected] of otherFailures) {
      response = errorResponse(status, marker, redirected);
      await assert.rejects(
        request,
        (error) =>
          error instanceof Error && !(error instanceof AdminSignInRequiredError)
      );
    }
    assert.equal(
      sends,
      2 + otherFailures.length,
      'no rejected or unknown operation is automatically replayed'
    );
  } finally {
    globalThis.fetch = originalFetch;
    if (originalWindow)
      Object.defineProperty(globalThis, 'window', originalWindow);
    else delete globalThis.window;
  }
});
