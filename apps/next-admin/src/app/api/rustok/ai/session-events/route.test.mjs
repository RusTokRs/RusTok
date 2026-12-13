import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import {
  ADMIN_SESSION_SIGN_IN_REQUIRED,
  ADMIN_SESSION_STATE_HEADER,
  RUSTOK_EXPECTED_SESSION_ID_HEADER,
  isCanonicalSessionId,
  isSameOriginRequest,
  markAdminSessionAdmissionFailure,
  notifyAdminSessionState,
  subscribeAdminSessionState
} from '../../../../../shared/api/auth-session.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./route.ts', import.meta.url), 'utf8')
    .replace(/^import[\s\S]+?;\n/gm, '')
    .replace(/^export /gm, '')
);
const sessionId = '11111111-1111-4111-8111-111111111111';
const otherSessionId = '22222222-2222-4222-8222-222222222222';
const subscription =
  'subscription AiSessionEvents { aiSessionEvents { sessionId } }';
const origin = 'https://admin.example.test';

function route(failure) {
  const sockets = [];
  const admissions = [];
  class Socket extends EventTarget {
    static CLOSING = 2;
    readyState = 0;
    sent = [];

    constructor(url, protocol) {
      super();
      this.url = String(url);
      this.protocol = protocol;
      sockets.push(this);
    }

    send(value) {
      this.sent.push(JSON.parse(value));
    }
    close() {
      this.readyState = Socket.CLOSING;
    }
    open() {
      this.readyState = 1;
      this.dispatchEvent(new Event('open'));
    }
    upstream(value) {
      this.dispatchEvent(
        new MessageEvent('message', { data: JSON.stringify(value) })
      );
    }
  }

  const POST = compileFunction(source + '\nreturn POST;', [
    'AI_SESSION_EVENTS_SUBSCRIPTION',
    'isCanonicalSessionId',
    'isSameOriginRequest',
    'markAdminSessionAdmissionFailure',
    'gatewaySessionHeaders',
    'readBoundedBody',
    'RUSTOK_API_BASE_URL',
    'WebSocket'
  ])(
    subscription,
    isCanonicalSessionId,
    isSameOriginRequest,
    markAdminSessionAdmissionFailure,
    async (request, options) => {
      admissions.push(options);
      if (request.headers.get('x-rustok-expected-session-id') !== sessionId) {
        return {
          error: {
            status: 409,
            code: 'SESSION_LINEAGE_MISMATCH',
            message: 'Scope changed'
          }
        };
      }
      if (failure) return { error: failure };
      return {
        headers: new Headers({
          authorization: 'Bearer server-token',
          'x-tenant-slug': 'example'
        })
      };
    },
    (request) => request.text(),
    'https://rustok.example.test',
    Socket
  );
  return { POST, sockets, admissions };
}

function request(headers = {}, body = { sessionId }) {
  return new Request(origin + '/api/rustok/ai/session-events', {
    method: 'POST',
    headers: {
      origin,
      'content-type': 'application/json',
      'x-rustok-expected-session-id': sessionId,
      ...headers
    },
    body: JSON.stringify(body)
  });
}

test('AI session events require same-origin session admission and a single session ID', async () => {
  const { POST, sockets, admissions } = route();
  assert.equal(
    (await POST(request({ origin: 'https://other.example.test' }))).status,
    403
  );
  assert.equal(
    (await POST(request({}, { sessionId, query: 'other operation' }))).status,
    400
  );
  assert.equal(
    (await POST(request({ 'x-rustok-expected-session-id': otherSessionId })))
      .status,
    409
  );
  assert.deepEqual(admissions, [{ requireSession: true }]);
  assert.equal(sockets.length, 0);
});

test('AI session events use a fixed upstream subscription and cancel it with the response', async () => {
  const { POST, sockets } = route();
  const response = await POST(
    request({ authorization: 'Bearer browser-token' })
  );
  const [socket] = sockets;
  assert.equal(socket.url, 'wss://rustok.example.test/api/graphql/ws');
  assert.equal(socket.protocol, 'graphql-transport-ws');
  assert.match(response.headers.get('content-type'), /^application\/x-ndjson/);
  const reader = response.body.getReader();
  try {
    socket.open();
    assert.deepEqual(socket.sent[0], {
      type: 'connection_init',
      payload: { token: 'server-token', tenantSlug: 'example' }
    });
    socket.upstream({ type: 'connection_ack' });
    const { id, type, payload } = socket.sent[1];
    assert.equal(type, 'subscribe');
    assert.deepEqual(payload, {
      query: subscription,
      variables: { sessionId }
    });
    const event = { sessionId, sequence: 1 };
    socket.upstream({
      type: 'next',
      id,
      payload: { data: { aiSessionEvents: event } }
    });
    assert.deepEqual(
      JSON.parse(new TextDecoder().decode((await reader.read()).value)),
      { event }
    );
  } finally {
    await reader.cancel();
  }
  assert.equal(socket.readyState, 2);
});

test('AI session events fence other owner sessions even on an admitted connection', async () => {
  const { POST, sockets } = route();
  const response = await POST(request());
  const [socket] = sockets;
  socket.open();
  socket.upstream({ type: 'connection_ack' });
  socket.upstream({
    type: 'next',
    id: socket.sent[1].id,
    payload: {
      data: {
        aiSessionEvents: {
          sessionId: otherSessionId,
          contentDelta: 'foreign event'
        }
      }
    }
  });
  assert.deepEqual(JSON.parse(await response.text()), {
    error: 'AI event stream returned an invalid session.'
  });
  assert.equal(socket.readyState, 2);
});

test('the AI reader reports an admission refusal for its own session before opening a stream', async () => {
  const local = route({
    status: 401,
    code: 'UNAUTHORIZED',
    message: 'Sign in again',
    retryable: false
  });
  const denied = await local.POST(request());
  assert.equal(denied.status, 401);
  assert.equal(
    denied.headers.get(ADMIN_SESSION_STATE_HEADER),
    ADMIN_SESSION_SIGN_IN_REQUIRED
  );
  assert.equal(denied.headers.get('set-cookie'), null);
  assert.equal(local.sockets.length, 0);

  const readerSource = stripTypeScriptTypes(
    readFileSync(
      new URL(
        '../../../../../../packages/rustok-ai/src/api/read-session-events.ts',
        import.meta.url
      ),
      'utf8'
    )
      .replace(/^import[\s\S]+?;\n/gm, '')
      .replace(
        'export async function readAiSessionEvents',
        'async function readAiSessionEvents'
      )
  );
  let response = denied;
  let opens = 0;
  let prompts = 0;
  const read = compileFunction(readerSource + '\nreturn readAiSessionEvents;', [
    'RUSTOK_EXPECTED_SESSION_ID_HEADER',
    'notifyAdminSessionState',
    'fetch'
  ])(
    RUSTOK_EXPECTED_SESSION_ID_HEADER,
    notifyAdminSessionState,
    async (url, init) => {
      opens++;
      assert.equal(url, '/api/rustok/ai/session-events');
      assert.equal(
        init.headers.get(RUSTOK_EXPECTED_SESSION_ID_HEADER),
        sessionId
      );
      assert.equal(init.redirect, 'error');
      return response;
    }
  );
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  globalThis.window = {};
  const unsubscribe = subscribeAdminSessionState(sessionId, () => {
    prompts++;
  });
  const unsubscribeOther = subscribeAdminSessionState(otherSessionId, () =>
    assert.fail('wrong lineage')
  );
  const load = (signal) =>
    read({
      sessionId: otherSessionId,
      expectedSessionId: sessionId,
      tenantId: 'tenant',
      tenantSlug: 'example',
      signal,
      onEvent: () => assert.fail('no stream was admitted')
    });
  try {
    await assert.rejects(
      load(new AbortController().signal),
      /stream unavailable/
    );
    assert.equal(prompts, 1);
    response = Response.json({ code: 'UNAUTHORIZED' }, { status: 401 });
    await assert.rejects(
      load(new AbortController().signal),
      /stream unavailable/
    );
    assert.equal(prompts, 1);
    response = denied;
    await assert.rejects(load(AbortSignal.abort()), /stream unavailable/);
    assert.equal(prompts, 1);
    assert.equal(
      opens,
      3,
      'one fetch per explicit call, no automatic reconnect'
    );
  } finally {
    unsubscribe();
    unsubscribeOther();
    if (originalWindow)
      Object.defineProperty(globalThis, 'window', originalWindow);
    else delete globalThis.window;
  }
});
