import { isCanonicalSessionId } from '@/shared/api/auth-session';
import { parseUserDirectoryStatus } from './user-status';
import type { RoleTarget } from './user-role-choice';

export type CreationStatus = NonNullable<
  ReturnType<typeof parseUserDirectoryStatus>
>;

export type CreateUserInput = {
  email: string;
  password: string;
  name?: string;
  roleTarget?: RoleTarget;
  status?: CreationStatus;
};

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === 'object'
    ? (value as Record<string, unknown>)
    : null;
}

export function readUserDirectoryAccess(me: unknown, actorId: string) {
  const row = asRecord(me);
  if (
    row?.id !== actorId ||
    typeof row.list !== 'boolean' ||
    typeof row.create !== 'boolean' ||
    typeof row.manage !== 'boolean'
  ) {
    throw new Error('Invalid user directory access response');
  }
  return {
    canList: row.list,
    canCreate: row.create || row.manage,
    canManage: row.manage
  };
}

export function isConfirmedCreation(
  input: CreateUserInput,
  value: unknown
): boolean {
  const user = asRecord(value);
  return (
    user !== null &&
    isCanonicalSessionId(user.id) &&
    user.email === input.email.trim().toLowerCase() &&
    typeof user.role === 'string' &&
    user.role.toLowerCase() === (input.roleTarget?.slug ?? 'customer') &&
    typeof user.status === 'string' &&
    parseUserDirectoryStatus(user.status) === (input.status ?? 'ACTIVE')
  );
}
