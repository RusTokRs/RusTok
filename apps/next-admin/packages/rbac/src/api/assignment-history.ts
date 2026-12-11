import { graphqlRequest } from '@/lib/graphql';
import { isCanonicalSessionId } from '@/shared/api/auth-session';
import type { GqlOpts } from './roles';

const HISTORY_QUERY = `
query RbacRoleAssignmentHistory($after: String, $userId: UUID) {
  rbacRoleAssignmentHistory(after: $after, userId: $userId) {
    items { cursor actorId userId occurredAt previousRoles { id slug } assignedRole { id slug } }
    nextAfter
  }
}`;

type Scope = Required<
  Pick<GqlOpts, 'tenantId' | 'tenantSlug' | 'expectedSessionId'>
>;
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

// Null means clear the filter; undefined means retain the prior filter.
export function parseHistoryUserFilter(
  value: string
): string | null | undefined {
  const uuid = value.trim().toLowerCase();
  if (!uuid) return null;
  return isCanonicalSessionId(uuid) ? uuid : undefined;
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
  userId: string | null
): value is AssignmentHistoryEntry {
  return (
    isRecord(value) &&
    isCursor(value.cursor, cursorPrefix) &&
    isCanonicalSessionId(value.actorId) &&
    isCanonicalSessionId(value.userId) &&
    (userId === null || value.userId === userId) &&
    typeof value.occurredAt === 'string' &&
    Number.isFinite(Date.parse(value.occurredAt)) &&
    isRole(value.assignedRole) &&
    Array.isArray(value.previousRoles) &&
    value.previousRoles.every(isRole)
  );
}

export async function loadRoleAssignmentHistory(
  scope: Scope,
  userId: string | null,
  after: string | null
) {
  if (
    !isCanonicalSessionId(scope.tenantId) ||
    !isCanonicalSessionId(scope.expectedSessionId) ||
    !scope.tenantSlug
  ) {
    throw new Error('Invalid RBAC history scope');
  }
  if (userId !== null && !isCanonicalSessionId(userId)) {
    throw new Error('Invalid role history user UUID');
  }
  const cursorPrefix = userId
    ? `${scope.tenantId}.${userId}.`
    : `${scope.tenantId}.`;
  const { rbacRoleAssignmentHistory: page } = await graphqlRequest<
    { after: string | null; userId: string | null },
    { rbacRoleAssignmentHistory?: unknown }
  >(HISTORY_QUERY, { after, userId }, null, scope.tenantSlug, {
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
      !isEntry(item, cursorPrefix, userId) ||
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
