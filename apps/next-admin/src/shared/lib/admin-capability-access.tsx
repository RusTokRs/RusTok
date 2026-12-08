'use client';

import * as React from 'react';
import { usePathname } from 'next/navigation';
import { graphqlRequest } from '@/shared/api/graphql';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

type Status = 'pending' | 'allowed' | 'denied' | 'unavailable';
type Decision = { status: Status; retry: () => void };
const AccessContext = React.createContext<ReadonlyMap<string, Decision>>(new Map());

export function AdminCapabilityAccessProvider({
  capability,
  query,
  field,
  children
}: {
  capability: string;
  query: string;
  field: string;
  children: React.ReactNode;
}) {
  const parent = React.useContext(AccessContext);
  const { scope, loading } = useDashboardSessionScope();
  const pathname = usePathname();
  const [attempt, setAttempt] = React.useState(0);
  const request = React.useMemo(
    () => scope ? { scope, pathname, attempt, capability, query, field } : null,
    [scope, pathname, attempt, capability, query, field]
  );
  const [observation, setObservation] = React.useState<{
    request: NonNullable<typeof request>;
    status: Status;
  } | null>(null);

  React.useEffect(() => {
    if (!request) return;
    let active = true;
    graphqlRequest<undefined, Record<string, unknown>>(
      request.query, undefined, null, request.scope.tenantSlug,
      { tenantId: request.scope.tenantId, expectedSessionId: request.scope.sessionId }
    ).then(data => {
      const allowed = data[request.field];
      if (typeof allowed !== 'boolean') throw new Error('Invalid admin capability decision');
      if (active) setObservation({ request, status: allowed ? 'allowed' : 'denied' });
    }).catch(() => {
      if (active) setObservation({ request, status: 'unavailable' });
    });
    return () => { active = false; };
  }, [request]);

  const status: Status = loading ? 'pending' : !scope ? 'denied'
    : observation && observation.request === request ? observation.status : 'pending';
  const retry = React.useCallback(() => setAttempt(n => n + 1), []);
  const decisions = React.useMemo(
    () => new Map(parent).set(capability, { status, retry }),
    [parent, capability, status, retry]
  );

  return <AccessContext.Provider value={decisions}>{children}</AccessContext.Provider>;
}

export function useAdminCapabilityDecisions() {
  return React.useContext(AccessContext);
}
