'use client';

import * as React from 'react';
import { usePathname } from 'next/navigation';
import {
  useDashboardSessionScope,
  type DashboardSessionScope
} from '@/shared/hooks/use-dashboard-session-scope';

type Status = 'pending' | 'allowed' | 'denied' | 'unavailable';
type Decision = { status: Status; retry: () => void };
const AccessContext = React.createContext<ReadonlyMap<string, Decision>>(
  new Map()
);

export function AdminCapabilityAccessProvider({
  capabilities,
  load,
  children
}: {
  capabilities: readonly string[];
  load: (scope: DashboardSessionScope) => Promise<Record<string, boolean>>;
  children: React.ReactNode;
}) {
  const parent = React.useContext(AccessContext);
  const { scope, loading } = useDashboardSessionScope();
  const pathname = usePathname();
  const [attempt, setAttempt] = React.useState(0);
  const request = React.useMemo(
    () => (scope ? { scope, pathname, attempt, capabilities, load } : null),
    [scope, pathname, attempt, capabilities, load]
  );
  const [observation, setObservation] = React.useState<{
    request: NonNullable<typeof request>;
    values: Record<string, boolean> | null;
  } | null>(null);

  React.useEffect(() => {
    if (!request) return;
    let active = true;
    request
      .load(request.scope)
      .then((values) => {
        if (
          request.capabilities.some((key) => typeof values[key] !== 'boolean')
        ) {
          throw new Error('Invalid admin capability decision');
        }
        if (active) setObservation({ request, values });
      })
      .catch(() => {
        if (active) setObservation({ request, values: null });
      });
    return () => {
      active = false;
    };
  }, [request]);

  const current = observation?.request === request ? observation : null;
  const retry = React.useCallback(() => setAttempt((n) => n + 1), []);
  const decisions = React.useMemo(() => {
    const next = new Map(parent);
    for (const key of capabilities) {
      const status: Status = loading
        ? 'pending'
        : !scope
          ? 'denied'
          : !current
            ? 'pending'
            : !current.values
              ? 'unavailable'
              : current.values[key]
                ? 'allowed'
                : 'denied';
      next.set(key, { status, retry });
    }
    return next;
  }, [parent, capabilities, loading, scope, current, retry]);

  return (
    <AccessContext.Provider value={decisions}>
      {children}
    </AccessContext.Provider>
  );
}

export function useAdminCapabilityDecisions() {
  return React.useContext(AccessContext);
}
