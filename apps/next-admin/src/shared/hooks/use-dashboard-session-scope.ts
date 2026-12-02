'use client';

import { useMemo } from 'react';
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
export function useDashboardSessionScope() {
  const { data: session, status } = useSession();
  const id = session?.user?.id;
  const tenantSlug = session?.user?.tenantSlug;
  const tenantId = session?.user?.tenantId;
  const sessionId = session?.user?.rustokSessionId;
  const scope = useMemo<DashboardSessionScope | null>(() => {
    if (status !== 'authenticated' || !isCanonicalSessionId(id) ||
        !tenantSlug || !isCanonicalSessionId(tenantId) || !isCanonicalSessionId(sessionId)) {
      return null;
    }
    return {
      key: JSON.stringify([id, tenantId, tenantSlug, sessionId]),
      actorId: id,
      tenantSlug,
      tenantId,
      sessionId
    };
  }, [status, id, tenantSlug, tenantId, sessionId]);
  const graphqlScope = useMemo(() => scope ? {
    tenantId: scope.tenantId,
    tenantSlug: scope.tenantSlug,
    expectedSessionId: scope.sessionId
  } : null, [scope]);
  return { scope, graphqlScope, loading: status === 'loading' };
}
