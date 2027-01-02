import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { setTimeout as delay } from 'node:timers/promises';
import test from 'node:test';

test('production default emits report-only CSP and nonces without enforcement', { timeout: 60_000 }, async () => {
  const origin = 'http://127.0.0.1:3269';
  const secret = randomBytes(32).toString('hex');
  const server = spawn(process.execPath, ['.next/standalone/apps/next-admin/server.js'], {
    env: {
      ...process.env,
      HOSTNAME: '127.0.0.1',
      PORT: '3269',
      AUTH_URL: origin,
      NEXTAUTH_URL: origin,
      AUTH_SECRET: secret,
      NEXTAUTH_SECRET: secret,
      RUSTOK_API_URL: 'http://127.0.0.1:3268',
      NEXT_PUBLIC_API_URL: 'http://127.0.0.1:3268',
      NEXT_PUBLIC_SENTRY_DISABLED: 'true',
      NEXT_TELEMETRY_DISABLED: '1',
      RUSTOK_STRICT_CSP: '0'
    },
    stdio: ['ignore', 'pipe', 'pipe']
  });
  let output = '';
  for (const stream of [server.stdout, server.stderr])
    stream.on('data', chunk => { output = (output + chunk).slice(-8000); });
  try {
    let response;
    for (let i = 0; i < 50; i++) {
      if (server.exitCode !== null) throw new Error('Admin process exited: ' + output);
      try {
        response = await fetch(origin + '/auth/sign-in', {
          headers: {
            accept: 'text/html',
            'x-nonce': 'attacker123',
            'content-security-policy': "default-src *",
            'content-security-policy-report-only': "style-src 'unsafe-inline'"
          },
          signal: AbortSignal.timeout(3000)
        });
        break;
      } catch { await delay(250); }
    }
    assert.equal(response?.status, 200, output);
    assert.equal(response.headers.get('content-security-policy'), null);
    const policy = response.headers.get('content-security-policy-report-only');
    const nonce = policy?.match(/'nonce-([^']+)'/)?.[1];
    assert.ok(nonce, 'report-only policy contains a host nonce');
    assert.notEqual(nonce, 'attacker123');
    assert.match(policy, /style-src-attr 'none'/);
    assert.match(policy, /script-src-attr 'none'/);
    assert.doesNotMatch(policy, /unsafe-inline|unsafe-eval/);
    assert.match(response.headers.get('cache-control'), /no-store/);
    const html = await response.text();
    assert.ok(html.includes(`nonce="${nonce}"`), 'renderer receives the same nonce');
    assert.ok(!html.includes('nonce="attacker123"'));
    assert.ok([...html.matchAll(/<script\b[^>]*>/g)].every(([tag]) => tag.includes(`nonce="${nonce}"`)),
      'all framework and theme script tags carry the report-only document nonce');
  } finally {
    if (server.exitCode === null) {
      server.kill('SIGTERM');
      await new Promise(resolve => server.once('exit', resolve));
    }
  }
});
