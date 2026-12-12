import { graphqlRequest } from '@/lib/graphql';
import { isCanonicalSessionId } from '@/shared/api/auth-session';
import type { GqlOpts } from './roles';

const HISTORY_QUERY = `
query RbacRoleAssignmentHistory(
  $after: String, $userId: UUID, $actorId: UUID,
  $occurredFrom: NaiveDate, $occurredThrough: NaiveDate
) {
  rbacRoleAssignmentHistory(
    after: $after, userId: $userId, actorId: $actorId,
    occurredFrom: $occurredFrom, occurredThrough: $occurredThrough
  ) {
    items { cursor actorId userId occurredAt previousRoles { id slug } assignedRole { id slug } }
    nextAfter
  }
}`;

type Scope = Required<
  Pick<GqlOpts, 'tenantId' | 'tenantSlug' | 'expectedSessionId'>
>;
export type HistoryFilters = {
  userId: string | null;
  actorId: string | null;
  occurredFrom: string | null;
  occurredThrough: string | null;
};

export const EMPTY_HISTORY_FILTERS: HistoryFilters = {
  userId: null,
  actorId: null,
  occurredFrom: null,
  occurredThrough: null
};

export type HistoryRole = { id: string; slug: string };
export type AssignmentHistoryEntry = {
  cursor: string;
  actorId: string;
  userId: string;
  occurredAt: string;
  previousRoles: HistoryRole[];
  assignedRole: HistoryRole;
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

function isRole(value: unknown): value is HistoryRole {
  return (
    isRecord(value) &&
    isCanonicalSessionId(value.id) &&
    typeof value.slug === 'string' &&
    value.slug.length > 0
  );
}

function isCalendarDate(value: string): boolean {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value) || value.startsWith('0000-')) {
    return false;
  }
  const date = new Date(value + 'T00:00:00Z');
  return (
    Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === value
  );
}

export function parseHistoryFilters(
  user: string,
  actor: string,
  from: string,
  through: string
): { filters: HistoryFilters } | { error: 'user' | 'actor' | 'dates' } {
  const userId = user.trim().toLowerCase();
  if (userId && !isCanonicalSessionId(userId)) return { error: 'user' };
  const actorId = actor.trim().toLowerCase();
  if (actorId && !isCanonicalSessionId(actorId)) return { error: 'actor' };
  if (
    (from && !isCalendarDate(from)) ||
    (through && !isCalendarDate(through)) ||
    (from && through && from > through)
  ) {
    return { error: 'dates' };
  }
  return {
    filters: {
      userId: userId || null,
      actorId: actorId || null,
      occurredFrom: from || null,
      occurredThrough: through || null
    }
  };
}

function matchesDate(
  value: unknown,
  { occurredFrom, occurredThrough }: HistoryFilters
): boolean {
  if (typeof value !== 'string') return false;
  const date = new Date(value);
  if (!Number.isFinite(date.getTime())) return false;
  const day = date.toISOString().slice(0, 10);
  return (
    (!occurredFrom || day >= occurredFrom) &&
    (!occurredThrough || day <= occurredThrough)
  );
}

function isCursor(value: unknown, prefix: string): value is string {
  return (
    typeof value === 'string' &&
    value.startsWith(prefix) &&
    value.length <= prefix.length + 28 &&
    /^[A-Za-z0-9+/]+={0,2}$/.test(value.slice(prefix.length))
  );
}

function isEntry(
  value: unknown,
  cursorPrefix: string,
  filters: HistoryFilters
): value is AssignmentHistoryEntry {
  return (
    isRecord(value) &&
    isCursor(value.cursor, cursorPrefix) &&
    isCanonicalSessionId(value.actorId) &&
    isCanonicalSessionId(value.userId) &&
    (filters.userId === null || value.userId === filters.userId) &&
    (filters.actorId === null || value.actorId === filters.actorId) &&
    matchesDate(value.occurredAt, filters) &&
    isRole(value.assignedRole) &&
    Array.isArray(value.previousRoles) &&
    value.previousRoles.every(isRole)
  );
}

export async function loadRoleAssignmentHistory(
  scope: Scope,
  filters: HistoryFilters,
  after: string | null
) {
  if (
    !isCanonicalSessionId(scope.tenantId) ||
    !isCanonicalSessionId(scope.expectedSessionId) ||
    !scope.tenantSlug
  ) {
    throw new Error('Invalid RBAC history scope');
  }
  const { userId, actorId, occurredFrom, occurredThrough } = filters;
  const tenantPrefix = userId
    ? `${scope.tenantId}.${userId}.`
    : `${scope.tenantId}.`;
  const actorPrefix = actorId
    ? `${tenantPrefix}actor.${actorId}.`
    : tenantPrefix;
  const cursorPrefix =
    occurredFrom || occurredThrough
      ? `${actorPrefix}dates.${occurredFrom ?? '-'}.${occurredThrough ?? '-'}.`
      : actorPrefix;
  const { rbacRoleAssignmentHistory: page } = await graphqlRequest<
    { after: string | null } & HistoryFilters,
    { rbacRoleAssignmentHistory?: unknown }
  >(HISTORY_QUERY, { after, ...filters }, null, scope.tenantSlug, {
    tenantId: scope.tenantId,
    expectedSessionId: scope.expectedSessionId
  });
  if (!isRecord(page) || !Array.isArray(page.items) || page.items.length > 20) {
    throw new Error('Invalid RBAC history page');
  }
  const items: AssignmentHistoryEntry[] = [];
  const seen = new Set<string>();
  for (const item of page.items as unknown[]) {
    if (
      !isEntry(item, cursorPrefix, filters) ||
      item.cursor === after ||
      seen.has(item.cursor)
    ) {
      throw new Error('Invalid RBAC history entry');
    }
    items.push(item);
    seen.add(item.cursor);
  }
  const nextAfter = page.nextAfter;
  if (
    nextAfter !== null &&
    (!isCursor(nextAfter, cursorPrefix) ||
      items.length !== 20 ||
      items.at(-1)?.cursor !== nextAfter)
  ) {
    throw new Error('Invalid RBAC history continuation');
  }
  return { items, nextAfter };
}
