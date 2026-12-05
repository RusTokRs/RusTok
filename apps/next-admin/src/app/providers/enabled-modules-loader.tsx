'use client';

import * as React from 'react';
import { DashboardProfileProvider } from '@/entities/user/dashboard-profile';
import { subscribeAdminSignInRequired } from '@/shared/api/auth-session';
import { AdminSignInRequiredError } from '@/shared/api/graphql';
import { fetchEnabledModules } from '@/shared/api/modules';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { EnabledModulesClientProvider } from '@/shared/lib/enabled-modules-context';
import { DataTableSkeleton } from '@/widgets/data-table';
import { DashboardSignInRequired } from './dashboard-sign-in-required';
import { ModulePolicyError } from './module-policy-error';

export function EnabledModulesLoader({
  observationKey,
  children
}: {
  observationKey: string;
  children: React.ReactNode;
}) {
  const { scope, loading } = useDashboardSessionScope();
  const sessionId = scope?.sessionId;
  const [rejectedSessionId, setRejectedSessionId] = React.useState<
    string | null
  >(null);
  const requiresSignIn =
    sessionId !== undefined && sessionId === rejectedSessionId;

  React.useLayoutEffect(() => {
    if (!sessionId) return;
    return subscribeAdminSignInRequired(sessionId, () => {
      setRejectedSessionId(sessionId);
    });
  }, [sessionId]);

  const [attempt, setAttempt] = React.useState(0);
  const retry = () => setAttempt((n) => n + 1);
  const request = React.useMemo(
    () => (scope ? { scope, observationKey, attempt } : null),
    [scope, observationKey, attempt]
  );
  const [observation, setObservation] = React.useState<{
    request: NonNullable<typeof request>;
    result:
      | { kind: 'ready'; modules: string[] }
      | { kind: 'failed' | 'sign-in-required' };
  } | null>(null);

  React.useEffect(() => {
    if (!request || requiresSignIn) return;
    let active = true;
    fetchEnabledModules({
      tenantSlug: request.scope.tenantSlug,
      tenantId: request.scope.tenantId,
      expectedSessionId: request.scope.sessionId
    })
      .then((modules) => {
        if (active)
          setObservation({ request, result: { kind: 'ready', modules } });
      })
      .catch((error: unknown) => {
        if (!active) return;
        setObservation({
          request,
          result: {
            kind:
              error instanceof AdminSignInRequiredError
                ? 'sign-in-required'
                : 'failed'
          }
        });
      });
    return () => {
      active = false;
    };
  }, [request, requiresSignIn]);

  if (loading) return <DataTableSkeleton columnCount={3} rowCount={4} />;
  if (!request || requiresSignIn) return <DashboardSignInRequired />;
  if (observation?.request !== request)
    return <DataTableSkeleton columnCount={3} rowCount={4} />;
  if (observation.result.kind === 'sign-in-required')
    return <DashboardSignInRequired />;
  if (observation.result.kind !== 'ready')
    return <ModulePolicyError onRetry={retry} />;
  return (
    <EnabledModulesClientProvider initialModules={observation.result.modules}>
      <DashboardProfileProvider scope={request.scope}>
        {children}
      </DashboardProfileProvider>
    </EnabledModulesClientProvider>
  );
}
