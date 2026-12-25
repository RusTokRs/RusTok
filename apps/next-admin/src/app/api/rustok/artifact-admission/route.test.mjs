import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { compileFunction } from 'node:vm';
import {
  isSameOriginRequest,
  markAdminSessionAdmissionFailure
} from '../../../../shared/api/auth-session.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./[[...operation]]/route.ts', import.meta.url), 'utf8')
    .replace(/^import[\s\S]+?;\n/gm, '')
    .replace('export async function POST', 'async function POST')
);

const scopeId = '11111111-1111-4111-8111-111111111111';
function setup() {
  const calls = [];
  const POST = compileFunction(source + '\nreturn POST;', [
    'isSameOriginRequest',
    'markAdminSessionAdmissionFailure',
    'gatewaySessionHeaders',
    'readBoundedBytes',
    'RUSTOK_API_BASE_URL',
    'fetch'
  ])(
    isSameOriginRequest,
    markAdminSessionAdmissionFailure,
    async (request, options) => {
      assert.equal(options.requireSession, true);
      if (request.headers.get('x-rustok-expected-session-id') !== scopeId) {
        return {
          error: {
            status: 409,
            code: 'SESSION_LINEAGE_MISMATCH',
            message: 'Scope changed',
            retryable: false
          }
        };
      }
      return {
        headers: new Headers({
          authorization: 'Bearer server-token',
          'x-tenant-id': scopeId
        })
      };
    },
    async (request, limit) => {
      const contents = new Uint8Array(await request.arrayBuffer());
      return contents.byteLength > limit ? null : contents;
    },
    'https://rustok.example.test',
    async (url, init) => {
      calls.push({ url, init });
      return Response.json(
        { accepted: true },
        { headers: { 'set-cookie': 'ignored=1' } }
      );
    }
  );
  return { POST, calls };
}
function request(body = '{"slug":"external","version":"1.0.0"}', headers = {}) {
  return new Request(
    'https://admin.example.test/api/rustok/artifact-admission',
    {
      method: 'POST',
      headers: {
        origin: 'https://admin.example.test',
        'x-rustok-expected-session-id': scopeId,
        'content-type': 'application/json',
        ...headers
      },
      body
    }
  );
}
const context = (...operation) => ({ params: Promise.resolve({ operation }) });

test('forwards only the exact preview and confirm endpoints with gateway-owned credentials', async () => {
  const { POST, calls } = setup();
  const preview = await POST(
    request(undefined, { authorization: 'Bearer injected' }),
    context('preview')
  );
  assert.equal(preview.status, 200);
  assert.equal(preview.headers.get('cache-control'), 'no-store');
  assert.equal(preview.headers.get('set-cookie'), null);
  assert.equal(
    calls[0].url,
    'https://rustok.example.test/api/modules/artifact-admission/preview'
  );
  assert.equal(
    calls[0].init.headers.get('authorization'),
    'Bearer server-token'
  );
  assert.equal(calls[0].init.redirect, 'error');
  const confirmation = JSON.stringify({
    slug: 'external',
    version: '1.0.0',
    confirmationDigest: 'sha256:' + 'a'.repeat(64),
    idempotencyKey: scopeId
  });
  await POST(request(confirmation), context());
  assert.equal(
    calls[1].url,
    'https://rustok.example.test/api/modules/artifact-admission'
  );
  assert.equal(calls[1].init.body, confirmation);
});

test('denies cross-origin, wrong scope, arbitrary paths, non-JSON and oversized data before forwarding', async () => {
  const { POST, calls } = setup();
  assert.equal(
    (
      await POST(
        request(undefined, { origin: 'https://evil.example' }),
        context()
      )
    ).status,
    403
  );
  assert.equal(
    (
      await POST(
        request(undefined, { 'x-rustok-expected-session-id': 'other' }),
        context()
      )
    ).status,
    409
  );
  assert.equal(
    (await POST(request(), context('preview', 'extra'))).status,
    404
  );
  assert.equal(
    (
      await POST(
        request(undefined, { 'content-type': 'text/plain' }),
        context()
      )
    ).status,
    415
  );
  assert.equal((await POST(request('x'.repeat(8193)), context())).status, 413);
  assert.equal(calls.length, 0);
});
