import assert from 'node:assert/strict';
import test from 'node:test';
import { adminDocumentCsp, adminCspMode } from './admin-csp.ts';

const attacker = {
  'x-nonce': 'attacker123',
  'content-security-policy': "script-src 'unsafe-inline'",
  'content-security-policy-report-only': "style-src 'unsafe-inline'",
  'accept': 'text/html'
};

test('admin production defaults to report-only; strict opt-in uses enforcement', () => {
  assert.equal(adminCspMode(true, false), 'report-only');
  assert.equal(adminCspMode(true, true), 'enforce');
  assert.equal(adminCspMode(false, false), 'off');
  assert.equal(adminCspMode(false, true), 'enforce');
});

test('each document gets one fresh policy and nonce; caller values are removed', () => {
  const a = adminDocumentCsp('/auth/sign-in', new Headers(attacker), true, false);
  const b = adminDocumentCsp('/auth/sign-in', new Headers(attacker), true, true);
  const n = a.headers.get('x-nonce');
  assert.equal(Buffer.from(n, 'base64').byteLength, 16);
  assert.notEqual(n, 'attacker123');
  assert.notEqual(n, b.headers.get('x-nonce'));
  assert.equal(a.policy.name, 'Content-Security-Policy-Report-Only');
  assert.equal(b.policy.name, 'Content-Security-Policy');
  assert.equal(a.headers.get('content-security-policy'), a.policy.value);
  assert.equal(a.headers.get('content-security-policy-report-only'), null);
  assert.equal(b.headers.get('content-security-policy'), b.policy.value);
  assert.ok(a.policy.value.includes(`script-src 'self' 'nonce-${n}' 'strict-dynamic'`));
  assert.ok(a.policy.value.includes(`style-src 'self' 'nonce-${n}'`));
  assert.match(a.policy.value, /connect-src 'self' https: wss:/);
  assert.match(a.policy.value, /frame-src 'self'/);
  assert.match(a.policy.value, /frame-ancestors 'none'/);
  assert.match(a.policy.value, /script-src-attr 'none'/);
  assert.match(a.policy.value, /style-src-attr 'none'/);
  assert.doesNotMatch(a.policy.value, /unsafe-inline|unsafe-eval|(?:^|\s)http:|(?:^|\s)ws:/);
});

test('API and explicit subresource bypasses still sanitize CSP headers', () => {
  for (const [path, request] of [
    ['/api/rustok/graphql', attacker],
    ['/api/graphql', attacker],
    ['/api/media/public/images/a/b', attacker],
    ['/api', { ...attacker, accept: '*/*' }],
    ['/icons/sample.svg', { ...attacker, accept: 'image/svg+xml', 'sec-fetch-dest': 'image' }]
  ]) {
    const result = adminDocumentCsp(path, new Headers(request), true, true);
    assert.equal(result.policy, null);
    for (const header of ['x-nonce', 'content-security-policy', 'content-security-policy-report-only'])
      assert.equal(result.headers.get(header), null);
  }
});

test('dotted document and ambiguous or RSC requests cannot bypass the policy', () => {
  for (const headers of [
    {},
    { accept: 'text/html', 'sec-fetch-dest': 'style' },
    { rsc: '1', 'sec-fetch-dest': 'script' },
    { 'sec-fetch-dest': 'object' },
    { 'sec-fetch-dest': 'iframe' },
    { accept: '*/*' }
  ]) {
    const result = adminDocumentCsp('/api-example.probe', new Headers(headers), true, true);
    assert.equal(result.policy.name, 'Content-Security-Policy');
  }
  const apiDocument = adminDocumentCsp('/api/auth-probe.missing', new Headers(attacker), true, true);
  assert.equal(apiDocument.policy.name, 'Content-Security-Policy');
});

test('development does not issue a policy unless opted in; eval and ws stay development-only', () => {
  const disabled = adminDocumentCsp('/', new Headers(attacker), false, false);
  assert.equal(disabled.policy, null);
  assert.equal(disabled.headers.get('content-security-policy'), null);
  assert.equal(disabled.headers.get('x-nonce'), null);
  const enabled = adminDocumentCsp('/', new Headers(), false, true);
  assert.match(enabled.policy.value, /'unsafe-eval'/);
  assert.match(enabled.policy.value, /connect-src 'self' https: wss: ws:/);
  assert.doesNotMatch(enabled.policy.value, /unsafe-inline|(?:^|\s)http:/);
});
