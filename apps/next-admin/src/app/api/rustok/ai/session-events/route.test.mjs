import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import { isCanonicalSessionId, isSameOriginRequest } from '../../../../../shared/api/auth-session.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./route.ts', import.meta.url), 'utf8')
    .replace(/^import[\s\S]+?;\n/gm, '')
    .replace(/^export /gm, '')
);
const sessionId = '11111111-1111-4111-8111-111111111111';
const otherSessionId = '22222222-2222-4222-8222-222222222222';
const subscription = 'subscription AiSessionEvents { aiSessionEvents { sessionId } }';
const origin = 'https://admin.example.test';

function route() {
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

    send(value) { this.sent.push(JSON.parse(value)); }
    close() { this.readyState = Socket.CLOSING; }
    open() {
      this.readyState = 1;
      this.dispatchEvent(new Event('open'));
    }
    upstream(value) {
      this.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(value) }));
    }
  }

  const POST = compileFunction(source + '\nreturn POST;', [
    'AI_SESSION_EVENTS_SUBSCRIPTION', 'isCanonicalSessionId', 'isSameOriginRequest',
    'gatewaySessionHeaders', 'readBoundedBody', 'RUSTOK_API_BASE_URL', 'WebSocket'
  ])(
    subscription, isCanonicalSessionId, isSameOriginRequest,
    async (request, options) => {
      admissions.push(options);
      if (request.headers.get('x-rustok-expected-session-id') !== sessionId) {
        return { error: { status: 409, code: 'SESSION_LINEAGE_MISMATCH', message: 'Scope changed' } };
      }
      return { headers: new Headers({ authorization: 'Bearer server-token', 'x-tenant-slug': 'example' }) };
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
  assert.equal((await POST(request({ origin: 'https://other.example.test' }))).status, 403);
  assert.equal((await POST(request({}, { sessionId, query: 'other operation' }))).status, 400);
  assert.equal((await POST(request({ 'x-rustok-expected-session-id': otherSessionId }))).status, 409);
  assert.deepEqual(admissions, [{ requireSession: true }]);
  assert.equal(sockets.length, 0);
});

test('AI session events use a fixed upstream subscription and cancel it with the response', async () => {
  const { POST, sockets } = route();
  const response = await POST(request({ authorization: 'Bearer browser-token' }));
  const [socket] = sockets;
  assert.equal(socket.url, 'wss://rustok.example.test/api/graphql/ws');
  assert.equal(socket.protocol, 'graphql-transport-ws');
  assert.match(response.headers.get('content-type'), /^application\/x-ndjson/);
  const reader = response.body.getReader();
  try {
    socket.open();
    assert.deepEqual(socket.sent[0], {
      type: 'connection_init', payload: { token: 'server-token', tenantSlug: 'example' }
    });
    socket.upstream({ type: 'connection_ack' });
    const { id, type, payload } = socket.sent[1];
    assert.equal(type, 'subscribe');
    assert.deepEqual(payload, { query: subscription, variables: { sessionId } });
    const event = { sessionId, sequence: 1 };
    socket.upstream({ type: 'next', id, payload: { data: { aiSessionEvents: event } } });
    assert.deepEqual(JSON.parse(new TextDecoder().decode((await reader.read()).value)), { event });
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
  socket.upstream({ type: 'next', id: socket.sent[1].id, payload: {
    data: { aiSessionEvents: { sessionId: otherSessionId, contentDelta: 'foreign event' } }
  } });
  assert.deepEqual(JSON.parse(await response.text()), { error: 'AI event stream returned an invalid session.' });
  assert.equal(socket.readyState, 2);
});
