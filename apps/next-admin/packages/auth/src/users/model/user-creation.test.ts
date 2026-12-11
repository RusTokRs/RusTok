import assert from 'node:assert/strict';
import test from 'node:test';
import {
  isConfirmedCreation,
  readCreationAccess,
  readCreationRoles
} from './user-creation';

const actorId = '11111111-1111-4111-8111-111111111111';
const newUserId = '22222222-2222-4222-8222-222222222222';
const role = {
  id: '33333333-3333-4333-8333-333333333333',
  slug: 'content_editor',
  displayName: 'Content Editor'
};

test('a create-only operator can request an active Customer without management access', () => {
  assert.deepEqual(
    readCreationAccess({ id: actorId, create: true, manage: false }, actorId),
    { canCreate: true, canManage: false }
  );
  assert.deepEqual(
    readCreationAccess({ id: actorId, create: false, manage: true }, actorId),
    { canCreate: true, canManage: true }
  );
  assert.deepEqual(
    readCreationAccess({ id: actorId, create: false, manage: false }, actorId),
    { canCreate: false, canManage: false }
  );
  assert.throws(() =>
    readCreationAccess({ id: newUserId, create: true, manage: true }, actorId)
  );
  assert.throws(() =>
    readCreationAccess({ id: actorId, create: 'true', manage: false }, actorId)
  );
});

test('creation role choices preserve the owner identity and reject ambiguous catalogs', () => {
  assert.deepEqual(readCreationRoles([]), []);
  assert.deepEqual(readCreationRoles([role]), [role]);
  for (const value of [
    null,
    [role, { ...role, slug: 'translator' }],
    [role, { ...role, id: newUserId }],
    [{ ...role, id: '00000000-0000-0000-0000-000000000000' }],
    [{ ...role, slug: ' CONTENT_EDITOR ' }]
  ]) {
    assert.throws(() => readCreationRoles(value));
  }
});

test('creation is confirmed only by a matching non-nil user receipt', () => {
  const input = {
    email: ' Editor@Example.test ',
    password: 'example-password'
  };
  const receipt = {
    id: newUserId,
    email: 'editor@example.test',
    role: 'customer',
    status: 'active'
  };
  assert.equal(isConfirmedCreation(input, receipt), true);
  const explicit = {
    ...input,
    roleTarget: { id: role.id, slug: role.slug },
    status: 'INACTIVE'
  } as const;
  assert.equal(
    isConfirmedCreation(explicit, {
      ...receipt,
      role: role.slug,
      status: 'inactive'
    }),
    true
  );
  assert.equal(isConfirmedCreation(explicit, receipt), false);
  for (const invalid of [
    null,
    { ...receipt, id: '00000000-0000-0000-0000-000000000000' },
    { ...receipt, email: 'another@example.test' },
    { ...receipt, role: 'admin' },
    { ...receipt, status: 'banned' }
  ]) {
    assert.equal(isConfirmedCreation(input, invalid), false);
  }
});
