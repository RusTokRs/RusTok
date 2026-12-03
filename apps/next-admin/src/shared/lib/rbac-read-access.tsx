'use client';

import * as React from 'react';
import { usePathname } from 'next/navigation';
import { graphqlRequest } from '@/shared/api/graphql';
import { useDashboardSessionScope, type DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

type Status = 'pending' | 'allowed' | 'denied' | 'unavailable';
type Access = { status: Status; scope: DashboardSessionScope | null; retry: () => void };
const RbacReadContext = React.createContext<Access | null>(null);

export function RbacReadAccessProvider({ children }: { children: React.ReactNode }) {
  const { scope, loading } = useDashboardSessionScope();
  const pathname = usePathname();
  const [attempt, setAttempt] = React.useState(0);
  const request = React.useMemo(() => scope ? { scope, pathname, attempt } : null,
    [scope, pathname, attempt]);
  const [observation, setObservation] = React.useState<{
    request: NonNullable<typeof request>;
    status: Status;
  } | null>(null);

  React.useEffect(() => {
    if (!request) return;
    let active = true;
    graphqlRequest<undefined, { rbacReadAllowed: boolean }>(
      'query RbacReadAccess { rbacReadAllowed }',
      undefined, null, request.scope.tenantSlug, {
        tenantId: request.scope.tenantId,
        expectedSessionId: request.scope.sessionId
      }
    ).then(data => {
      if (typeof data.rbacReadAllowed !== 'boolean') throw new Error('Invalid RBAC read decision');
      if (active) setObservation({ request, status: data.rbacReadAllowed ? 'allowed' : 'denied' });
    }).catch(() => {
      if (active) setObservation({ request, status: 'unavailable' });
    });
    return () => { active = false; };
  }, [request]);

  const status: Status = loading ? 'pending' : !scope
    ? 'denied' : observation && observation.request === request ? observation.status : 'pending';
  const retry = React.useCallback(() => setAttempt(n => n + 1), []);
  return <RbacReadContext.Provider value={{ status, scope, retry }}>
    {children}
  </RbacReadContext.Provider>;
}

export function useRbacReadAccess(): Access {
  const access = React.useContext(RbacReadContext);
  if (!access) throw new Error('RBAC read access provider is missing');
  return access;
}
