import assert from 'node:assert/strict';
import test from 'node:test';
import { submitAdminCredentials } from './auth-credentials.ts';

const attempt = '11111111-1111-4111-8111-111111111111';
const previousAttempt = '22222222-2222-4222-8222-222222222222';
const tenantId = '33333333-3333-4333-8333-333333333333';
const userId = '44444444-4444-4444-8444-444444444444';
const lineage = '55555555-5555-4555-8555-555555555555';
const ok = {
  ok: true,
  status: 200,
  url: 'https://admin.example.test/dashboard'
};
const form = {
  email: 'operator@example.test',
  password: 'synthetic',
  tenantSlug: 'demo'
};

function user(overrides = {}) {
  return {
    credentialAttemptId: attempt,
    tenantSlug: form.tenantSlug,
    tenantId,
    id: userId,
    rustokSessionId: lineage,
    emailVerificationRequired: false,
    ...overrides
  };
}

test('login and registration confirm only the session from their submitted attempt', async () => {
  for (const action of ['login', 'register']) {
    const pending = action === 'register';
    const observed = await submitAdminCredentials(
      { ...form, action },
      {
        newAttemptId: () => attempt,
        async submit({ credentialAttemptId, action: submittedAction }) {
          assert.equal(credentialAttemptId, attempt);
          assert.equal(submittedAction, action);
          return ok;
        },
        async readSession() {
          return { user: user({ emailVerificationRequired: pending }) };
        }
      }
    );
    assert.deepEqual(observed, {
      kind: 'confirmed',
      emailVerificationRequired: pending
    });
  }
});

test('an older same-account session or incomplete projection does not confirm a new login', async () => {
  const projections = [
    null,
    { user: user({ credentialAttemptId: previousAttempt }) },
    { user: user({ credentialAttemptId: null }) },
    { user: user({ rustokSessionId: null }) },
    { user: user({ tenantSlug: 'different-workspace' }) },
    { user: user({ emailVerificationRequired: undefined }) }
  ];
  for (const projection of projections) {
    let sends = 0;
    const outcome = await submitAdminCredentials(
      { ...form, action: 'login' },
      {
        newAttemptId: () => attempt,
        async submit() {
          sends += 1;
          return ok;
        },
        async readSession() {
          return projection;
        }
      }
    );
    assert.deepEqual(outcome, { kind: 'unconfirmed' });
    assert.equal(sends, 1);
  }
});

test('explicit auth errors and unconfirmed responses do not adopt an existing session', async () => {
  for (const [receipt, kind] of [
    [{ ...ok, error: 'CredentialsSignin', code: 'credentials' }, 'rejected'],
    [
      { ...ok, error: 'CredentialsSignin', code: 'rate_limited' },
      'rate-limited'
    ],
    [
      { ...ok, error: 'CredentialsSignin', code: 'session_unconfirmed' },
      'unconfirmed'
    ],
    [{ ...ok, error: 'CredentialsSignin' }, 'unconfirmed'],
    [{ ...ok, error: 'Configuration' }, 'unconfirmed'],
    [
      { ...ok, status: 503, error: 'CredentialsSignin', code: 'credentials' },
      'unconfirmed'
    ],
    [{ ...ok, code: 'session_unconfirmed' }, 'unconfirmed'],
    [{ ...ok, status: 202 }, 'unconfirmed'],
    [{ ...ok, url: null }, 'unconfirmed'],
    [undefined, 'unconfirmed']
  ]) {
    let reads = 0;
    const outcome = await submitAdminCredentials(
      { ...form, action: 'register' },
      {
        newAttemptId: () => attempt,
        async submit() {
          return receipt;
        },
        async readSession() {
          reads += 1;
          return { user: user() };
        }
      }
    );
    assert.deepEqual(outcome, { kind });
    assert.equal(reads, 0);
  }
});
