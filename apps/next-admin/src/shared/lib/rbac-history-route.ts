import { isCanonicalSessionId } from '@/shared/api/auth-session';

export const RBAC_ROLES_PATH = '/dashboard/roles';
const HISTORY_USER_QUERY = 'history_user_id';

/** A passive initial filter. The destination must still authorize the read. */
export function roleHistoryHref(userId: string): string | null {
  if (!isCanonicalSessionId(userId)) return null;
  const query = new URLSearchParams({ [HISTORY_USER_QUERY]: userId });
  return `${RBAC_ROLES_PATH}?${query}`;
}

export function roleHistoryUserFromQuery(
  searchParams: Pick<URLSearchParams, 'getAll'> | null
): string | null {
  const values = searchParams?.getAll(HISTORY_USER_QUERY) ?? [];
  const userId = values.length === 1 ? values[0]?.trim().toLowerCase() : null;
  return isCanonicalSessionId(userId) ? userId : null;
}
