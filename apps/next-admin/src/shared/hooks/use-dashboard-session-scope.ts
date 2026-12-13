'use client';

import { createContext, useContext, useMemo } from 'react';
import type { Session } from 'next-auth';
import { useSession } from 'next-auth/react';
import { isCanonicalSessionId } from '@/shared/api/auth-session';

export interface DashboardSessionScope {
  key: string;
  actorId: string;
  tenantSlug: string;
  tenantId: string;
  sessionId: string;
}

/** Non-secret intent scope only. The server independently verifies credentials. */
export function dashboardSessionScope(
  user: Session['user'] | undefined
): DashboardSessionScope | null {
  const { id, tenantSlug, tenantId, rustokSessionId: sessionId } = user ?? {};
  if (
    !isCanonicalSessionId(id) ||
    !tenantSlug ||
    !isCanonicalSessionId(tenantId) ||
    !isCanonicalSessionId(sessionId)
  ) {
    return null;
  }
  return {
    key: JSON.stringify([id, tenantId, tenantSlug, sessionId]),
    actorId: id,
    tenantSlug,
    tenantId,
    sessionId
  };
}

/** The dashboard can revalidate, but never adopt a new identity in an old document. */
export const DashboardDocumentScope =
  createContext<DashboardSessionScope | null>(null);

export function useDashboardSessionScope() {
  const documentScope = useContext(DashboardDocumentScope);
  const { data: session, status } = useSession();
  const observed =
    status === 'authenticated' ? dashboardSessionScope(session?.user) : null;
  const sessionChanged =
    observed !== null && observed.key !== documentScope?.key;
  const scope = observed !== null && !sessionChanged ? documentScope : null;
  const graphqlScope = useMemo(
    () =>
      scope
        ? {
            tenantId: scope.tenantId,
            tenantSlug: scope.tenantSlug,
            expectedSessionId: scope.sessionId
          }
        : null,
    [scope]
  );
  return {
    scope,
    graphqlScope,
    loading: status === 'loading',
    sessionChanged,
    documentSessionId: documentScope?.sessionId
  };
}
