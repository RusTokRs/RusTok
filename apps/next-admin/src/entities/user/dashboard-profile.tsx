'use client';

import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState
} from 'react';
import { graphqlRequest } from '@/shared/api/graphql';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

export type DashboardProfile = {
  id: string;
  name: string | null;
  email: string;
  role: string;
};

type Observation =
  | { kind: 'loading' | 'failed'; profile: null }
  | { kind: 'ready'; profile: DashboardProfile };

type DashboardProfileContext = {
  observation: Observation;
  retry: () => void;
  accept: (response: unknown) => boolean;
};

const ProfileContext = createContext<DashboardProfileContext | null>(null);
export const DASHBOARD_PROFILE_QUERY =
  'query AdminProfile { me { id email name role } }';

function observedProfile(
  value: unknown,
  actorId: string
): DashboardProfile | null {
  if (typeof value !== 'object' || value === null) return null;
  const { id, name, email, role } = value as Partial<DashboardProfile>;
  if (
    id !== actorId ||
    !(name === null || typeof name === 'string') ||
    typeof email !== 'string' ||
    !email.trim() ||
    typeof role !== 'string'
  )
    return null;
  return { id, name, email, role };
}

export function DashboardProfileProvider({
  scope,
  children
}: {
  scope: DashboardSessionScope;
  children: ReactNode;
}) {
  return (
    <ScopedDashboardProfile key={scope.key} scope={scope}>
      {children}
    </ScopedDashboardProfile>
  );
}

function ScopedDashboardProfile({
  scope,
  children
}: {
  scope: DashboardSessionScope;
  children: ReactNode;
}) {
  const [observation, setObservation] = useState<Observation>({
    kind: 'loading',
    profile: null
  });
  const [attempt, setAttempt] = useState(0);
  const revision = useRef(0);

  const accept = useCallback(
    (response: unknown) => {
      const profile = observedProfile(response, scope.actorId);
      if (!profile) return false;
      // A read already in flight must not overwrite an acknowledged write.
      revision.current++;
      setObservation({ kind: 'ready', profile });
      return true;
    },
    [scope.actorId]
  );

  useEffect(() => {
    const started = ++revision.current;
    let active = true;
    void graphqlRequest<undefined, { me: unknown }>(
      DASHBOARD_PROFILE_QUERY,
      undefined,
      undefined,
      scope.tenantSlug,
      { tenantId: scope.tenantId, expectedSessionId: scope.sessionId }
    )
      .then(({ me }) => {
        if (!active || started !== revision.current) return;
        if (!accept(me)) throw new Error('Unconfirmed dashboard profile');
      })
      .catch(() => {
        if (active && started === revision.current) {
          setObservation({ kind: 'failed', profile: null });
        }
      });
    return () => {
      active = false;
    };
  }, [accept, attempt, scope]);

  const retry = useCallback(() => {
    revision.current++;
    setObservation({ kind: 'loading', profile: null });
    setAttempt((n) => n + 1);
  }, []);

  return (
    <ProfileContext.Provider value={{ observation, retry, accept }}>
      {children}
    </ProfileContext.Provider>
  );
}

export function useDashboardProfile(): DashboardProfileContext {
  const context = useContext(ProfileContext);
  if (!context) throw new Error('DashboardProfileProvider is missing');
  return context;
}
