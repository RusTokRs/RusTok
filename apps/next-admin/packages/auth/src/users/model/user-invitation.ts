import { isCanonicalSessionId } from '@/shared/api/auth-session';
import {
  isUserRoleSlug,
  readUserRoleChoices,
  type RoleTarget,
  type UserRoleChoice
} from './user-role-choice';

export const INVITE_PAGE_SIZE = 20;
export const DEFAULT_INVITE_ROLE = 'default';

export type InviteInput = { email: string; roleTarget?: RoleTarget };
export type UserInviteStatus = 'ISSUED' | 'USED' | 'EXPIRED' | 'REVOKED';

export type InviteLedgerFilters = {
  search: string | null;
  issuedFrom: string | null;
  issuedThrough: string | null;
};

export const EMPTY_INVITE_LEDGER_FILTERS: InviteLedgerFilters = {
  search: null,
  issuedFrom: null,
  issuedThrough: null
};

function isCalendarDate(value: string): boolean {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value) || value.startsWith('0000-')) {
    return false;
  }
  const date = new Date(value + 'T00:00:00Z');
  return (
    Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === value
  );
}

export function prepareInviteLedgerFilters(
  search: string,
  from: string,
  through: string
): InviteLedgerFilters | null {
  if (
    (from && !isCalendarDate(from)) ||
    (through && !isCalendarDate(through)) ||
    (from && through && from > through)
  ) {
    return null;
  }
  return {
    search: search.trim() || null,
    issuedFrom: from || null,
    issuedThrough: through || null
  };
}

export type UserInvitation = {
  status: UserInviteStatus;
  id: string;
  email: string;
  role: string;
  expiresAt: string;
  revokedAt: string | null;
  createdAt: string;
  consumedAt: string | null;
};

export function readInviteRoleChoices(value: unknown): UserRoleChoice[] {
  const choices = readUserRoleChoices(value);
  if (choices.some((choice) => choice.slug === 'customer')) {
    throw new Error('Invalid explicit invitation role choice');
  }
  return choices;
}

export function prepareInvite(
  email: string,
  selectedRole: string,
  choices: readonly UserRoleChoice[]
): InviteInput | null {
  const mailbox = email.trim();
  if (!mailbox) return null;
  if (selectedRole === DEFAULT_INVITE_ROLE) return { email: mailbox };
  try {
    const selected = readInviteRoleChoices(choices).find(
      (role) => role.id === selectedRole
    );
    return selected
      ? { email: mailbox, roleTarget: { id: selected.id, slug: selected.slug } }
      : null;
  } catch {
    return null;
  }
}

function readRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function isOwnerTimestamp(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.test(
      value
    ) &&
    Number.isFinite(Date.parse(value))
  );
}

function isInviteStatus(value: unknown): value is UserInviteStatus {
  return (
    value === 'ISSUED' ||
    value === 'USED' ||
    value === 'EXPIRED' ||
    value === 'REVOKED'
  );
}

export function isRevocableInvitation(invite: UserInvitation): boolean {
  return (
    invite.status === 'ISSUED' &&
    invite.revokedAt === null &&
    invite.consumedAt === null
  );
}

function readInvite(value: unknown): UserInvitation | null {
  const row = readRecord(value);
  if (!row) return null;
  const {
    id,
    email,
    role,
    expiresAt,
    revokedAt,
    createdAt,
    consumedAt,
    status
  } = row;
  if (
    !isCanonicalSessionId(id) ||
    typeof email !== 'string' ||
    !email ||
    /[\s\p{Cc}]/u.test(email) ||
    !isUserRoleSlug(role) ||
    !isOwnerTimestamp(expiresAt) ||
    !isOwnerTimestamp(createdAt) ||
    (consumedAt !== null && !isOwnerTimestamp(consumedAt)) ||
    !isInviteStatus(status) ||
    (status !== 'REVOKED' && (status === 'USED') !== (consumedAt !== null)) ||
    (revokedAt !== null && !isOwnerTimestamp(revokedAt)) ||
    (status === 'REVOKED') !== (revokedAt !== null)
  ) {
    return null;
  }
  return {
    id,
    email,
    role,
    expiresAt,
    revokedAt,
    createdAt,
    consumedAt,
    status
  };
}

function readInvitations(value: unknown): UserInvitation[] {
  if (!Array.isArray(value) || value.length > INVITE_PAGE_SIZE) {
    throw new Error('Invalid invitation ledger response');
  }
  const ids = new Set<string>();
  return value.map((row: unknown) => {
    const invite = readInvite(row);
    if (!invite || ids.has(invite.id)) {
      throw new Error('Invalid invitation ledger row');
    }
    ids.add(invite.id);
    return invite;
  });
}

export type UserInviteLedgerPage = {
  items: UserInvitation[];
  nextAfter: string | null;
};

export function readInviteLedger(
  value: unknown,
  after: string | null,
  status?: UserInviteStatus | null
): UserInviteLedgerPage {
  const page = readRecord(value);
  const items = readInvitations(page?.items);
  const nextAfter = page?.nextAfter;
  if (
    items.some(
      (item) => item.id === after || (status && item.status !== status)
    ) ||
    (nextAfter !== null &&
      (!isCanonicalSessionId(nextAfter) ||
        items.length !== INVITE_PAGE_SIZE ||
        items.at(-1)?.id !== nextAfter))
  ) {
    throw new Error('Invalid invitation ledger continuation');
  }
  return { items, nextAfter };
}

/** Return the one-time credential only after verifying its owner receipt. */
export function confirmedInviteToken(
  value: unknown,
  input: InviteInput,
  actorId: string
): string | null {
  const issued = readRecord(value);
  const invite = readInvite(issued?.invite);
  return invite &&
    isRevocableInvitation(invite) &&
    invite.email === input.email.trim().toLowerCase() &&
    invite.role === (input.roleTarget?.slug ?? 'customer') &&
    readRecord(issued?.invite)?.issuedBy === actorId &&
    typeof issued?.token === 'string' &&
    /^[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/.test(issued.token)
    ? issued.token
    : null;
}

export function isConfirmedRevocation(
  value: unknown,
  expected: UserInvitation
): boolean {
  const receipt = readInvite(value);
  return (
    receipt !== null &&
    isRevocableInvitation(expected) &&
    receipt.id === expected.id &&
    receipt.email === expected.email &&
    receipt.role === expected.role &&
    receipt.expiresAt === expected.expiresAt &&
    receipt.createdAt === expected.createdAt &&
    receipt.status === 'REVOKED' &&
    receipt.consumedAt === null
  );
}

export function buildInvitationLink(
  origin: string,
  token: string,
  tenant: string
): string {
  const url = new URL('/accept-invite', origin);
  url.searchParams.set('token', token);
  url.searchParams.set('tenant', tenant);
  return url.toString();
}
