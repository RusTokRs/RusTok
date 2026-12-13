'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { getIggyConnectorConfiguration } from '../api/iggy-connector';
import { IggyConnectorForm } from '../components/iggy-connector-form';

export function IggyConnectorPage() {
  return <IggyConnectorSettings />;
}

export function IggyConnectorSettings({
  onReadinessChange
}: {
  onReadinessChange?: (ready: boolean) => void;
}) {
  const { graphqlScope: opts } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!opts) throw new Error('Sign in to continue.');
    return getIggyConnectorConfiguration(opts);
  }, [opts]);
  const { result, reload } = useAdminQuery(load);
  if (result.status === 'loading')
    return <p role='status'>Loading Iggy connector…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!opts) return null;

  return (
    <IggyConnectorForm
      configuration={result.data}
      opts={opts}
      onSaved={reload}
      onReadinessChange={onReadinessChange}
    />
  );
}
