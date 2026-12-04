'use client';

import * as React from 'react';
import { fetchEnabledModules } from '@/shared/api/modules';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { EnabledModulesClientProvider } from '@/shared/lib/enabled-modules-context';
import { DataTableSkeleton } from '@/widgets/data-table';
import { DashboardSignInRequired } from './dashboard-sign-in-required';
import { ModulePolicyError } from './module-policy-error';

export function EnabledModulesLoader({ observationKey, children }: {
  observationKey: string;
  children: React.ReactNode;
}) {
  const { scope, loading } = useDashboardSessionScope();
  const [attempt, setAttempt] = React.useState(0);
  const retry = () => setAttempt(n => n + 1);
  const request = React.useMemo(() => scope ? { scope, observationKey, attempt } : null,
    [scope, observationKey, attempt]);
  const [observation, setObservation] = React.useState<{
    request: NonNullable<typeof request>;
    modules?: string[];
    failed?: boolean;
  } | null>(null);

  React.useEffect(() => {
    if (!request) return;
    let active = true;
    fetchEnabledModules({
      tenantSlug: request.scope.tenantSlug,
      tenantId: request.scope.tenantId,
      expectedSessionId: request.scope.sessionId
    }).then(modules => {
      if (active) setObservation({ request, modules });
    }).catch(() => {
      if (active) setObservation({ request, failed: true });
    });
    return () => { active = false; };
  }, [request]);

  if (loading) return <DataTableSkeleton columnCount={3} rowCount={4} />;
  if (!request) return <DashboardSignInRequired />;
  if (observation?.request !== request) return <DataTableSkeleton columnCount={3} rowCount={4} />;
  if (observation.failed) return <ModulePolicyError onRetry={retry} />;
  if (!observation.modules) return <ModulePolicyError onRetry={retry} />;
  return (
    <EnabledModulesClientProvider initialModules={observation.modules}>
      {children}
    </EnabledModulesClientProvider>
  );
}
