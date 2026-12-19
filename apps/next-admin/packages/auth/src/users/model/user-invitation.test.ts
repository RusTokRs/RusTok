import assert from 'node:assert/strict';
import test from 'node:test';
import {
  buildInvitationLink,
  confirmedInviteToken,
  DEFAULT_INVITE_ROLE,
  INVITE_PAGE_SIZE,
  isConfirmedRevocation,
  isRevocableInvitation,
  prepareInvite,
  prepareInviteLedgerFilters,
  readInviteLedger,
  readInviteRoleChoices
} from './user-invitation';

const actorId = '11111111-1111-4111-8111-111111111111';
const roleId = '22222222-2222-4222-8222-222222222222';
const invite = {
  id: '33333333-3333-4333-8333-333333333333',
  email: 'editor@example.test',
  role: 'customer',
  status: 'ISSUED' as const,
  expiresAt: '2026-12-18T15:00:00+00:00',
  revokedAt: null,
  createdAt: '2026-12-11T15:00:00Z',
  consumedAt: null
};
const role = { id: roleId, slug: 'editor', displayName: 'Editor' };
const token = 'synthetic.payload.signature';

const readInvitations = (items: unknown) =>
  readInviteLedger({ items, nextAfter: null }, null).items;

test('ledger continuation is the final row of a full server page', () => {
  const items = Array.from({ length: INVITE_PAGE_SIZE }, (_, index) => ({
    ...invite,
    id: `33333333-3333-4333-8333-${String(index).padStart(12, '0')}`
  }));
  const nextAfter = items.at(-1)?.id;
  assert.ok(nextAfter);
  assert.equal(
    readInviteLedger({ items, nextAfter }, null).nextAfter,
    nextAfter
  );
  assert.throws(() =>
    readInviteLedger({ items: [invite], nextAfter: invite.id }, null)
  );
  assert.throws(() => readInviteLedger({ items, nextAfter: invite.id }, null));
  assert.throws(() => readInviteLedger({ items, nextAfter }, nextAfter));
  assert.throws(() => readInviteLedger({ items, nextAfter }, null, 'USED'));
});

test('ledger date inputs accept open or inclusive UTC days only', () => {
  assert.deepEqual(
    prepareInviteLedgerFilters(' editor@ ', '2024-02-29', '2024-02-29'),
    {
      search: 'editor@',
      issuedFrom: '2024-02-29',
      issuedThrough: '2024-02-29'
    }
  );
  assert.equal(
    prepareInviteLedgerFilters('', '', '2024-02-29')?.issuedFrom,
    null
  );
  assert.equal(prepareInviteLedgerFilters('', '2025-02-29', ''), null);
  assert.equal(prepareInviteLedgerFilters('', '', '0000-01-01'), null);
  assert.equal(
    prepareInviteLedgerFilters('', '2024-03-01', '2024-02-29'),
    null
  );
});

test('a missing explicit role never becomes a default Customer invitation', () => {
  assert.deepEqual(
    prepareInvite(' editor@example.test ', DEFAULT_INVITE_ROLE, []),
    {
      email: invite.email
    }
  );
  assert.deepEqual(prepareInvite(invite.email, role.id, [role]), {
    email: invite.email,
    roleTarget: { id: role.id, slug: role.slug }
  });
  assert.equal(prepareInvite(invite.email, role.id, []), null);
  assert.equal(
    prepareInvite(invite.email, role.id, [{ ...role, slug: 'customer' }]),
    null
  );
  assert.equal(prepareInvite(' ', DEFAULT_INVITE_ROLE, []), null);
});

test('malformed invitation choices cannot select a role or change the default', () => {
  assert.deepEqual(readInviteRoleChoices([]), []);
  assert.deepEqual(readInviteRoleChoices([role]), [role]);
  for (const choices of [
    [role, { ...role, slug: 'moderator' }],
    [role, { ...role, displayName: ' ' }],
    [role, { ...role, id: actorId, slug: 'customer' }]
  ]) {
    assert.throws(() => readInviteRoleChoices(choices));
    assert.equal(prepareInvite(invite.email, role.id, choices), null);
    assert.deepEqual(
      prepareInvite(invite.email, DEFAULT_INVITE_ROLE, choices),
      {
        email: invite.email
      }
    );
  }
});

test('ledger rejects duplicate rows and strips unsolicited credentials', () => {
  assert.deepEqual(readInvitations([{ ...invite, token }]), [invite]);
  assert.throws(() => readInvitations([invite, invite]));
  assert.throws(() => readInvitations([{ ...invite, expiresAt: 'unknown' }]));
  assert.throws(() => readInvitations([{ ...invite, revokedAt: '' }]));
  assert.throws(() =>
    readInvitations(Array(INVITE_PAGE_SIZE + 1).fill(invite))
  );
});

test('terminal status comes from the owner and prevents revocation controls', () => {
  assert.equal(isRevocableInvitation(invite), true);
  for (const status of ['USED', 'EXPIRED'] as const) {
    const consumedAt = status === 'USED' ? '2026-12-12T15:00:00Z' : null;
    const [terminal] = readInvitations([{ ...invite, status, consumedAt }]);
    assert.ok(terminal);
    assert.equal(terminal.status, status);
    assert.equal(terminal.consumedAt, consumedAt);
    assert.equal(terminal.createdAt, invite.createdAt);
    assert.equal(isRevocableInvitation(terminal), false);
  }
  const [revoked] = readInvitations([
    {
      ...invite,
      status: 'REVOKED',
      revokedAt: '2026-12-12T15:00:00Z'
    }
  ]);
  assert.ok(revoked);
  assert.equal(isRevocableInvitation(revoked), false);
  assert.throws(() => readInvitations([{ ...invite, status: 'UNKNOWN' }]));
  assert.throws(() => readInvitations([{ ...invite, status: 'USED' }]));
  assert.throws(() => readInvitations([{ ...invite, createdAt: 'unknown' }]));
  assert.throws(() =>
    readInvitations([{ ...invite, consumedAt: invite.expiresAt }])
  );
  assert.throws(() => readInvitations([{ ...invite, status: 'REVOKED' }]));
});

test('issuance exposes a token only for the expected actor, email and role', () => {
  const input = { email: ' Editor@Example.test ' };
  const issued = { invite: { ...invite, issuedBy: actorId }, token };
  assert.equal(confirmedInviteToken(issued, input, actorId), token);
  assert.equal(confirmedInviteToken(issued, input, roleId), null);
  assert.equal(
    confirmedInviteToken(issued, { email: 'other@example.test' }, actorId),
    null
  );
  assert.equal(
    confirmedInviteToken(issued, { ...input, roleTarget: role }, actorId),
    null
  );
  for (const invalid of [
    null,
    { ...issued, token: ' ' },
    { ...issued, invite: { ...issued.invite, status: 'USED' } },
    { ...issued, invite: { ...issued.invite, id: '' } },
    { ...issued, invite: { ...issued.invite, revokedAt: invite.expiresAt } }
  ]) {
    assert.equal(confirmedInviteToken(invalid, input, actorId), null);
  }
});

test('revocation requires a receipt for the same invitation with a real revocation instant', () => {
  const receipt = {
    ...invite,
    status: 'REVOKED',
    revokedAt: '2026-12-12T15:00:00Z'
  };
  assert.equal(isConfirmedRevocation(receipt, invite), true);
  assert.equal(isConfirmedRevocation(invite, invite), false);
  assert.equal(
    isConfirmedRevocation({ ...receipt, id: actorId }, invite),
    false
  );
  assert.equal(
    isConfirmedRevocation({ ...receipt, role: 'editor' }, invite),
    false
  );
  assert.equal(
    isConfirmedRevocation({ ...receipt, expiresAt: receipt.revokedAt }, invite),
    false
  );
  assert.equal(
    isConfirmedRevocation(
      { ...receipt, consumedAt: receipt.revokedAt },
      invite
    ),
    false
  );
});

test('one-time links use the public route and keep the tenant and token separate', () => {
  const url = new URL(
    buildInvitationLink(
      'https://admin.example.test/dashboard/users',
      'safe+value',
      'x&token=other'
    )
  );
  assert.equal(url.origin, 'https://admin.example.test');
  assert.equal(url.pathname, '/accept-invite');
  assert.deepEqual(
    [...url.searchParams],
    [
      ['token', 'safe+value'],
      ['tenant', 'x&token=other']
    ]
  );
});
