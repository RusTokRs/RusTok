'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { listWorkflows } from '../api/workflows';
import { WorkflowsTable } from '../components/workflows-table';

export default function WorkflowsPage() {
  const { scope, graphqlScope: opts } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!opts) throw new Error('Sign in to view workflows.');
    return listWorkflows(opts);
  }, [opts]);
  const { result } = useAdminQuery(load);
  if (result.status === 'loading')
    return <p role='status'>Loading workflows…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!scope || !opts) return null;
  return (
    <div className='space-y-6'>
      <div className='space-y-4'>
        <WorkflowsTable
          data={result.data}
          layoutKey={JSON.stringify([
            'next-admin',
            scope.tenantId,
            scope.actorId,
            'workflow-list'
          ])}
        />
      </div>
    </div>
  );
}
