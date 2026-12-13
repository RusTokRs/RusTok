'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { getEmailSettings } from '../api/email';
import { EmailSettingsForm } from '../components/email-settings-form';

export function EmailSettingsPage() {
  const { graphqlScope: opts } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!opts) throw new Error('Sign in to continue.');
    return getEmailSettings(opts);
  }, [opts]);
  const { result } = useAdminQuery(load);
  if (result.status === 'loading')
    return <p role='status'>Loading email settings…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!opts) return null;
  const snapshot = result.data;

  return (
    <EmailSettingsForm
      initialSettings={snapshot.settings}
      initialSchemaVersion={snapshot.schemaVersion}
      opts={opts}
    />
  );
}

export default EmailSettingsPage;
