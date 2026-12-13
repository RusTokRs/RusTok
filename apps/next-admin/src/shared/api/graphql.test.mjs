import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import {
  ADMIN_GRAPHQL_DISPATCH_HEADER,
  ADMIN_SESSION_CHANGED,
  ADMIN_SESSION_SIGN_IN_REQUIRED,
  ADMIN_SESSION_STATE_HEADER,
  RUSTOK_AUTH_ADMISSION_HEADER,
  RUSTOK_DIRECT_SESSION_UNAVAILABLE,
  isSameOriginRequest,
  markAdminSessionAdmissionFailure,
  markAdminSignInRequired,
  subscribeAdminSessionState
} from './auth-session.ts';
import {
  AdminGraphqlGatewayError,
  AdminSignInRequiredError,
  graphqlRequest
} from './graphql.ts';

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

test('browser GraphQL separates gateway dispatch, sign-in and owner outcomes', async () => {
  const originalFetch = globalThis.fetch;
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  let observed;
  let response;
  let sends = 0;
  const currentId = '11111111-1111-4111-8111-111111111111';
  const otherId = '22222222-2222-4222-8222-222222222222';
  const notices = [];
  const unsubscribe = subscribeAdminSessionState(currentId, (state) => {
    if (state === ADMIN_SESSION_SIGN_IN_REQUIRED) notices.push(currentId);
  });
  const unsubscribeOther = subscribeAdminSessionState(otherId, (state) => {
    if (state === ADMIN_SESSION_SIGN_IN_REQUIRED) notices.push(otherId);
  });
  globalThis.window = {};
  globalThis.fetch = async (url, options) => {
    sends += 1;
    observed = { url, headers: new Headers(options.headers) };
    return response;
  };

  function errorResponse(
    status,
    marker,
    redirected = false,
    dispatch = 'not-forwarded'
  ) {
    const headers = new Headers({ 'Content-Type': 'application/json' });
    if (marker) headers.set(ADMIN_SESSION_STATE_HEADER, marker);
    if (dispatch) headers.set(ADMIN_GRAPHQL_DISPATCH_HEADER, dispatch);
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

  const request = (expectedSessionId = currentId) =>
    graphqlRequest(query, { slug: 'x' }, 'unused-token', 'tenant-a', {
      graphqlUrl: 'https://not-the-browser-bff.invalid/graphql',
      expectedSessionId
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
        error.dispatch === 'not-forwarded' &&
        error.outcome === undefined &&
        error.retryable === false
    );

    assert.deepEqual(
      notices,
      [currentId],
      'only the rejected lineage is notified'
    );

    // Keep an unscoped error local to its caller, even with a valid marker.
    response = errorResponse(401, ADMIN_SESSION_SIGN_IN_REQUIRED);
    await assert.rejects(() => request(null), AdminSignInRequiredError);
    assert.deepEqual(notices, [currentId]);

    const otherFailures = [
      [401, null],
      [401, ADMIN_SESSION_SIGN_IN_REQUIRED, false, null],
      [401, 'other-state'],
      [401, ADMIN_SESSION_SIGN_IN_REQUIRED, true],
      [401, ADMIN_SESSION_SIGN_IN_REQUIRED, false, 'unknown'],
      [403, null],
      [409, null],
      [429, null],
      [503, ADMIN_SESSION_SIGN_IN_REQUIRED],
      [200, ADMIN_SESSION_SIGN_IN_REQUIRED]
    ];
    for (const [status, marker, redirected, dispatch] of otherFailures) {
      response = errorResponse(status, marker, redirected, dispatch);
      await assert.rejects(
        request,
        (error) =>
          error instanceof Error && !(error instanceof AdminSignInRequiredError)
      );
    }
    assert.deepEqual(
      notices,
      [currentId],
      'ordinary errors must not prompt sign-in'
    );
    assert.equal(
      sends,
      3 + otherFailures.length,
      'no rejected or unknown operation is automatically replayed'
    );

    // Exercise the actual route's receipt over the pinned Apollo HTTP adapter.
    // A plain, disposable mutation document is never sent to a real owner.
    const routeSource = stripTypeScriptTypes(
      readFileSync(
        new URL('../../app/api/rustok/graphql/route.ts', import.meta.url),
        'utf8'
      )
        .replace(/^import[\s\S]+?;\n/gm, '')
        .replace('export async function POST', 'async function POST')
    );
    let admission;
    let ownerReply;
    let forwards = 0;
    let forwardedHostToken;
    const post = compileFunction(routeSource + '\nreturn POST;', [
      'ADMIN_GRAPHQL_DISPATCH_HEADER',
      'markAdminSessionAdmissionFailure',
      'markAdminSignInRequired',
      'RUSTOK_AUTH_ADMISSION_HEADER',
      'RUSTOK_DIRECT_SESSION_UNAVAILABLE',
      'isSameOriginRequest',
      'gatewaySessionHeaders',
      'MAX_BODY_BYTES',
      'readBoundedBody',
      'RUSTOK_API_BASE_URL',
      'fetch'
    ])(
      ADMIN_GRAPHQL_DISPATCH_HEADER,
      markAdminSessionAdmissionFailure,
      markAdminSignInRequired,
      RUSTOK_AUTH_ADMISSION_HEADER,
      RUSTOK_DIRECT_SESSION_UNAVAILABLE,
      isSameOriginRequest,
      () => admission(),
      1024,
      (request) => request.text(),
      'https://rustok.example.test',
      (_url, init) => {
        forwards += 1;
        forwardedHostToken = init.headers.get('x-rustok-host-token');
        return ownerReply();
      }
    );
    const browserMutation = () =>
      graphqlRequest('mutation SaveDraft { saveDraft { id } }');
    async function gatewayResponse(additionalHeaders = {}) {
      return post(
        new Request('https://admin.example.test/api/rustok/graphql', {
          method: 'POST',
          headers: {
            origin: 'https://admin.example.test',
            'content-type': 'application/json',
            ...additionalHeaders
          },
          body: '{"query":"mutation SaveDraft { saveDraft { id } }"}'
        })
      );
    }

    admission = () => ({
      error: {
        status: 409,
        code: 'SESSION_REFRESH_CONFLICT',
        message: 'Recheck the signed-in session.',
        retryable: false
      }
    });
    response = await gatewayResponse();
    await assert.rejects(
      browserMutation,
      (error) =>
        error instanceof AdminGraphqlGatewayError &&
        !(error instanceof AdminSignInRequiredError) &&
        error.code === 'SESSION_REFRESH_CONFLICT' &&
        error.status === 409 &&
        error.dispatch === 'not-forwarded' &&
        error.outcome === undefined &&
        !error.retryable
    );

    admission = () => {
      throw new Error('Session service unavailable');
    };
    response = await gatewayResponse();
    await assert.rejects(
      browserMutation,
      (error) =>
        error instanceof AdminGraphqlGatewayError &&
        error.code === 'SERVICE_UNAVAILABLE' &&
        error.status === 503 &&
        error.dispatch === 'not-forwarded' &&
        error.outcome === undefined &&
        error.retryable
    );
    assert.equal(forwards, 0);

    admission = () => ({ headers: new Headers() });
    ownerReply = () => {
      throw new Error('Connection closed');
    };
    response = await gatewayResponse();
    await assert.rejects(
      browserMutation,
      (error) =>
        error instanceof AdminGraphqlGatewayError &&
        error.status === 503 &&
        error.dispatch === 'unknown' &&
        error.outcome === undefined &&
        !error.retryable
    );
    assert.equal(forwards, 1);

    ownerReply = () => errorResponse(401, ADMIN_SESSION_SIGN_IN_REQUIRED);
    response = await gatewayResponse();
    assert.equal(response.headers.get(ADMIN_GRAPHQL_DISPATCH_HEADER), null);
    assert.equal(response.headers.get(ADMIN_SESSION_STATE_HEADER), null);
    await assert.rejects(
      browserMutation,
      (error) =>
        error instanceof Error && !(error instanceof AdminGraphqlGatewayError)
    );
    assert.equal(forwards, 2);
    ownerReply = () =>
      Response.json(
        { error: 'unauthorized' },
        {
          status: 401,
          headers: {
            [RUSTOK_AUTH_ADMISSION_HEADER]: RUSTOK_DIRECT_SESSION_UNAVAILABLE
          }
        }
      );

    // The marker never becomes session advice for an anonymous dispatch.
    response = await gatewayResponse();
    assert.equal(response.headers.get(RUSTOK_AUTH_ADMISSION_HEADER), null);
    await assert.rejects(
      browserMutation,
      (error) =>
        error instanceof Error && !(error instanceof AdminGraphqlGatewayError)
    );

    admission = () => ({
      headers: new Headers({ authorization: 'Bearer test-only' })
    });
    response = await gatewayResponse();
    assert.equal(response.headers.get(RUSTOK_AUTH_ADMISSION_HEADER), null);
    assert.equal(response.headers.get('set-cookie'), null);
    await assert.rejects(
      browserMutation,
      (error) =>
        error instanceof AdminSignInRequiredError &&
        error.dispatch === 'not-executed' &&
        error.outcome === undefined &&
        !error.retryable
    );
    assert.equal(forwards, 4);

    response = new Response('incomplete receipt', {
      status: 503,
      headers: {
        'content-type': 'application/json',
        [ADMIN_GRAPHQL_DISPATCH_HEADER]: 'unknown'
      }
    });
    await assert.rejects(
      browserMutation,
      (error) =>
        error instanceof Error && !(error instanceof AdminGraphqlGatewayError)
    );

    ownerReply = () =>
      Response.json({
        errors: [
          {
            message: 'Owner refused the draft',
            extensions: {
              code: 'INVALID_DRAFT',
              retryable: false,
              outcome: 'rejected'
            }
          }
        ]
      });
    response = await gatewayResponse();
    await assert.rejects(
      browserMutation,
      (error) =>
        !(error instanceof AdminGraphqlGatewayError) &&
        error.code === 'INVALID_DRAFT' &&
        error.outcome === 'rejected'
    );
    assert.equal(forwards, 5);
    assert.equal(sends, 11 + otherFailures.length);
    assert.deepEqual(notices, [currentId]);

    const hostHeader = { 'x-rustok-host-token': 'operator-ingress-test-token' };
    ownerReply = () =>
      Response.json({ data: { eventDeliveryConfiguration: {} } });
    const operatorResponse = await gatewayResponse(hostHeader);
    assert.equal(forwardedHostToken, hostHeader['x-rustok-host-token']);
    assert.equal(operatorResponse.headers.has('x-rustok-host-token'), false);

    admission = () => ({ headers: new Headers() });
    await gatewayResponse(hostHeader);
    assert.equal(forwardedHostToken, null);

    const beforeCrossOrigin = forwards;
    const crossOrigin = await gatewayResponse({
      ...hostHeader,
      origin: 'https://other.example.test'
    });
    assert.equal(crossOrigin.status, 403);
    assert.equal(forwards, beforeCrossOrigin);

    // The identity comes from the actual outbound request, not the current
    // mutable options object when an older response arrives.
    const options = { expectedSessionId: currentId };
    response = errorResponse(
      401,
      ADMIN_SESSION_SIGN_IN_REQUIRED,
      false,
      'not-executed'
    );
    const pending = graphqlRequest(
      query,
      { slug: 'x' },
      undefined,
      'tenant-a',
      options
    );
    options.expectedSessionId = otherId;
    await assert.rejects(pending, AdminSignInRequiredError);
    assert.equal(
      observed.headers.get('x-rustok-expected-session-id'),
      currentId
    );
    assert.deepEqual(notices, [currentId, currentId]);

    const changes = [];
    const subscribeChanges = (id) =>
      subscribeAdminSessionState(id, (state) => {
        if (state === ADMIN_SESSION_CHANGED) changes.push(id);
      });
    const stopCurrent = subscribeChanges(currentId);
    const stopOther = subscribeChanges(otherId);
    try {
      // Only a pre-dispatch, same-intent response may invalidate this tab.
      const beforeReplacement = forwards;
      admission = () => ({
        error: {
          status: 409,
          code: 'SESSION_REPLACED',
          message: 'Reload this page.',
          retryable: false
        }
      });
      response = await gatewayResponse();
      assert.equal(
        response.headers.get(ADMIN_SESSION_STATE_HEADER),
        ADMIN_SESSION_CHANGED
      );
      assert.equal(forwards, beforeReplacement);
      const oldOptions = { expectedSessionId: currentId };
      const rejected = graphqlRequest(
        query,
        { slug: 'x' },
        undefined,
        'tenant-a',
        oldOptions
      );
      oldOptions.expectedSessionId = otherId;
      await assert.rejects(
        rejected,
        (e) =>
          e instanceof AdminGraphqlGatewayError &&
          e.code === 'SESSION_REPLACED' &&
          !e.retryable
      );
      assert.deepEqual(changes, [currentId]);
      for (const [status, redirected, dispatch] of [
        [409, true, 'not-forwarded'],
        [409, false, 'unknown'],
        [503, false, 'not-forwarded']
      ]) {
        response = errorResponse(
          status,
          ADMIN_SESSION_CHANGED,
          redirected,
          dispatch
        );
        await assert.rejects(request(currentId));
      }
      assert.deepEqual(changes, [currentId]);
    } finally {
      stopOther();
      stopCurrent();
    }
    unsubscribe();
    response = errorResponse(401, ADMIN_SESSION_SIGN_IN_REQUIRED);
    await assert.rejects(() => request(currentId), AdminSignInRequiredError);
    assert.deepEqual(notices, [currentId, currentId]);
  } finally {
    unsubscribe();
    unsubscribeOther();
    globalThis.fetch = originalFetch;
    if (originalWindow)
      Object.defineProperty(globalThis, 'window', originalWindow);
    else delete globalThis.window;
  }
});
