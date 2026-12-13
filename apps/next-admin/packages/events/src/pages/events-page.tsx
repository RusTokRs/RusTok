'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { getEventDeliveryConfiguration, getEventsStatus } from '../api/events';
import { EventsForm } from '../components/events-form';

export function EventsPage({ errorMessage }: { errorMessage: string }) {
  const { graphqlScope: opts } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!opts) throw new Error('Sign in to continue.');
    return Promise.all([
      getEventsStatus(opts),
      getEventDeliveryConfiguration(opts)
    ]);
  }, [opts]);
  const { result, reload } = useAdminQuery(load);
  if (result.status === 'loading')
    return <p role='status'>Loading event configuration…</p>;
  if (result.status === 'error') return <p role='alert'>{errorMessage}</p>;
  if (!opts) return null;
  const [status, configuration] = result.data;

  return (
    <EventsForm
      status={status}
      configuration={configuration}
      opts={opts}
      onSaved={reload}
    />
  );
}
